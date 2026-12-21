//! M2-09 / M2-11: `chamferd` daemon, MCP stdio + HTTP, durable jobs, and the
//! external-agent captioned vertical video flow.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// Render-backed tests skip on machines without FFmpeg (same policy as the
/// M1 CLI/media tests); CI installs FFmpeg so they always run there.
fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        Command::new(tool)
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_chamferd")
}

fn generate_video(path: &Path, width: u32, height: u32, seconds: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={width}x{height}:rate=30:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "30",
            "-pix_fmt",
            "yuv420p",
            path.to_str().unwrap(),
        ])
        .status()
        .expect("ffmpeg must be installed");
    assert!(status.success(), "ffmpeg failed");
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|window| window == b"\r\n") {
        let header = String::from_utf8_lossy(&data[..pos]);
        let size = usize::from_str_radix(header.trim(), 16).unwrap_or(0);
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        let take = size.min(data.len());
        out.extend_from_slice(&data[..take]);
        data = &data[take..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

fn http_request(
    addr: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).expect("connect to chamferd");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        payload.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("http header terminator");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body_bytes = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(&raw[split + 4..])
    } else {
        raw[split + 4..].to_vec()
    };
    let value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
    (status, value)
}

struct Daemon {
    child: Child,
    addr: String,
}

impl Daemon {
    fn start(project: &Path, dir: &Path, token: &str, create: bool) -> Self {
        let mut args = vec![
            "--project".to_owned(),
            project.display().to_string(),
            "--port".to_owned(),
            "0".to_owned(),
            "--width".to_owned(),
            "180".to_owned(),
            "--height".to_owned(),
            "320".to_owned(),
            "--fps".to_owned(),
            "30".to_owned(),
            "--actor".to_owned(),
            format!("agent:autopilot:{token}:{}", dir.display()),
        ];
        if create {
            args.push("--create".to_owned());
        }
        let mut child = Command::new(bin())
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn chamferd");
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read chamferd banner");
        let addr = line
            .trim()
            .strip_prefix("chamferd listening on http://")
            .unwrap_or_else(|| panic!("unexpected chamferd banner: {line:?}"))
            .to_owned();
        Self { child, addr }
    }

    fn stop(self) {
        drop(self);
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mcp_tool(addr: &str, session: &str, token: &str, id: u64, name: &str, args: Value) -> Value {
    let (status, response) = http_request(
        addr,
        "POST",
        &format!("/v1/projects/{session}/mcp"),
        Some(token),
        Some(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": args}
        })),
    );
    assert_eq!(status, 200, "mcp call {name}: {response}");
    assert_eq!(
        response["result"]["isError"], false,
        "{name} failed: {response}"
    );
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap_or_else(|err| panic!("{name} text not JSON: {err}: {text}"))
}

#[test]
fn daemon_serves_http_mcp_and_keeps_jobs_across_restart() {
    if !ffmpeg_available() {
        eprintln!(
            "skipping daemon_serves_http_mcp_and_keeps_jobs_across_restart: ffmpeg/ffprobe not found"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source.mp4");
    generate_video(&source, 180, 320, "0.5");
    let project = root.join("Daemon.chamfer");
    let token = "daemon-secret";

    let daemon = Daemon::start(&project, root, token, true);
    let addr = daemon.addr.clone();

    let (status, health) = http_request(&addr, "GET", "/health", None, None);
    assert_eq!(status, 200);
    assert_eq!(health["ok"], true);

    let (status, _) = http_request(&addr, "GET", "/v1/projects", None, None);
    assert_eq!(status, 401);

    let (status, opened) = http_request(
        &addr,
        "POST",
        "/v1/projects/open",
        Some(token),
        Some(&json!({"path": project.display().to_string()})),
    );
    assert_eq!(status, 200, "open: {opened}");
    let session = opened["session_id"].as_str().unwrap().to_owned();
    let (_, listed) = http_request(&addr, "GET", "/v1/projects", Some(token), None);
    assert_eq!(listed["count"], 1);

    let (status, init) = http_request(
        &addr,
        "POST",
        &format!("/v1/projects/{session}/mcp"),
        Some(token),
        Some(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})),
    );
    assert_eq!(status, 200);
    assert_eq!(init["result"]["serverInfo"]["name"], "chamfer");
    let (_, tools) = http_request(
        &addr,
        "POST",
        &format!("/v1/projects/{session}/mcp"),
        Some(token),
        Some(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
    );
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 55);

    let imported = mcp_tool(
        &addr,
        &session,
        token,
        3,
        "media_import",
        json!({"paths": [source.display().to_string()]}),
    );
    assert_eq!(imported["data"]["verified"], true);
    let asset_id = imported["data"]["assets"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let asset_duration = imported["data"]["assets"][0]["duration"].as_i64().unwrap();
    let imported_revision = imported["revision"].as_u64().unwrap();

    let applied = mcp_tool(
        &addr,
        &session,
        token,
        4,
        "op_apply",
        json!({
            "base_revision": imported_revision,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {
                    "id": "clip-1",
                    "name": "clip-1",
                    "asset_id": asset_id,
                    "start": 0,
                    "duration": asset_duration
                }
            }],
            "intent": "daemon e2e"
        }),
    );
    assert_eq!(applied["data"]["verified"], true);

    let output = root.join("daemon-out.mp4");
    let started = mcp_tool(
        &addr,
        &session,
        token,
        5,
        "render_start",
        json!({"output": output.display().to_string(), "crf": 30}),
    );
    let job_id = started["data"]["job_id"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(120);
    let job = loop {
        let status = mcp_tool(
            &addr,
            &session,
            token,
            6,
            "job_status",
            json!({"job_id": job_id}),
        );
        let state = status["data"]["job"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if state == "done" {
            break status["data"]["job"].clone();
        }
        assert!(
            state == "queued" || state == "running",
            "unexpected state {state}: {status}"
        );
        assert!(Instant::now() < deadline, "job did not finish");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(job["result"]["frames"], 15, "job: {job}");
    assert!(output.is_file());
    daemon.stop();

    // Restart the daemon on the same bundle: session, timeline and job survive.
    let daemon = Daemon::start(&project, root, token, false);
    let addr = daemon.addr.clone();
    let (status, opened) = http_request(
        &addr,
        "POST",
        "/v1/projects/open",
        Some(token),
        Some(&json!({"path": project.display().to_string()})),
    );
    assert_eq!(status, 200, "reopen: {opened}");
    let session = opened["session_id"].as_str().unwrap().to_owned();
    let timeline = mcp_tool(&addr, &session, token, 7, "timeline_get", json!({}));
    assert_eq!(timeline["revision"], imported_revision + 1);
    assert_eq!(timeline["data"]["tracks"][0]["clips"][0]["id"], "clip-1");
    let restored = mcp_tool(
        &addr,
        &session,
        token,
        8,
        "job_status",
        json!({"job_id": job_id}),
    );
    assert_eq!(restored["data"]["job"]["status"], "done");
    assert_eq!(restored["data"]["job"]["result"]["frames"], 15);
    assert_eq!(restored["data"]["job"]["output"], job["output"]);
    let history = mcp_tool(&addr, &session, token, 9, "history_list", json!({}));
    assert!(history["data"]["total"].as_u64().unwrap() >= 2);
    daemon.stop();
}

struct StdioClient {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl StdioClient {
    fn spawn(project: &Path, dir: &Path, width: u32, height: u32, create: bool) -> Self {
        let mut args = vec![
            "--mcp-stdio".to_owned(),
            "--project".to_owned(),
            project.display().to_string(),
            "--width".to_owned(),
            width.to_string(),
            "--height".to_owned(),
            height.to_string(),
            "--fps".to_owned(),
            "30".to_owned(),
            "--actor".to_owned(),
            format!("mcp-client:autopilot:stdio-token:{}", dir.display()),
        ];
        if create {
            args.push("--create".to_owned());
        }
        let mut child = Command::new(bin())
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn chamferd --mcp-stdio");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin: Some(stdin),
            stdout,
            next_id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let mut line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        })
        .to_string();
        line.push('\n');
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(line.as_bytes()).unwrap();
        stdin.flush().unwrap();
        loop {
            let mut response = String::new();
            let read = self
                .stdout
                .read_line(&mut response)
                .expect("read stdio response");
            assert!(read > 0, "chamferd closed stdout before answering {method}");
            let value: Value = serde_json::from_str(&response)
                .unwrap_or_else(|err| panic!("invalid JSON-RPC line: {err}: {response:?}"));
            if value.get("id") == Some(&json!(id)) {
                return value;
            }
        }
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        let response = self.request("tools/call", json!({"name": name, "arguments": args}));
        if response["result"]["isError"] == Value::Bool(true) {
            panic!("tool {name} failed: {response}");
        }
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text)
            .unwrap_or_else(|err| panic!("tool {name} text not JSON: {err}: {text}"))
    }

    fn finish(mut self) {
        self.stdin.take();
        let status = self.child.wait().expect("wait chamferd");
        assert!(
            status.success(),
            "chamferd --mcp-stdio exited with {status}"
        );
    }
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_stdio_transport_serves_tools_and_exits_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let project = root.join("Stdio.chamfer");
    let mut client = StdioClient::spawn(&project, root, 180, 320, true);

    let init = client.request("initialize", json!({}));
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(init["result"]["serverInfo"]["name"], "chamfer");
    let tools = client.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 55);
    assert!(names.contains(&"recipe_run"));
    let prompts = client.request("prompts/list", json!({}));
    assert_eq!(prompts["result"]["prompts"].as_array().unwrap().len(), 11);

    let summary = client.tool("project_summary", json!({}));
    assert_eq!(summary["data"]["project"]["name"], "Chamfer Project");
    assert_eq!(summary["data"]["sequence"]["width"], 180);
    assert_eq!(summary["revision"], 0);
    let capabilities = client.tool("capabilities", json!({}));
    assert_eq!(
        capabilities["data"]["recipes"].as_array().unwrap().len(),
        11
    );
    let error = client.request(
        "tools/call",
        json!({"name": "recipe_run", "arguments": {"recipe": "missing"}}),
    );
    assert_eq!(error["result"]["isError"], true);
    assert!(error["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("unknown_recipe"));
    client.finish();
}

#[test]
fn external_agent_produces_captioned_vertical_video_with_verified_receipts() {
    if !ffmpeg_available() {
        eprintln!(
            "skipping external_agent_produces_captioned_vertical_video_with_verified_receipts: ffmpeg/ffprobe not found"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("horizontal.mp4");
    // 16:9 source so the vertical-reframe recipe has real scale work to do.
    generate_video(&source, 1920, 1080, "0.5");
    let project = root.join("Gate.chamfer");
    let mut client = StdioClient::spawn(&project, root, 1080, 1920, true);

    let init = client.request("initialize", json!({}));
    assert_eq!(init["result"]["serverInfo"]["name"], "chamfer");

    let imported = client.tool(
        "media_import",
        json!({"paths": [source.display().to_string()], "intent": "bring in the source clip"}),
    );
    assert_eq!(imported["data"]["verified"], true);
    assert_eq!(imported["data"]["receipt"]["verified"], true);
    let asset_id = imported["data"]["assets"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let duration_ticks = imported["data"]["assets"][0]["duration"].as_i64().unwrap();

    let revision = imported["revision"].as_u64().unwrap();
    let applied = client.tool(
        "op_apply",
        json!({
            "base_revision": revision,
            "ops": [{
                "type": "add_clip",
                "track_id": "V1",
                "clip": {
                    "id": "clip-1",
                    "name": "clip-1",
                    "asset_id": asset_id,
                    "start": 0,
                    "duration": duration_ticks,
                    "source_start": 0
                }
            }],
            "intent": "first cut on the vertical timeline"
        }),
    );
    assert_eq!(applied["data"]["verified"], true);
    assert_eq!(applied["data"]["receipt"]["verified"], true);

    let analysis = client.tool(
        "analysis_start",
        json!({
            "asset_id": asset_id,
            "kinds": ["transcript"],
            "text": "chamfer turns a horizontal clip into a captioned vertical video"
        }),
    );
    assert_eq!(analysis["data"]["status"], "done");
    assert_eq!(
        analysis["data"]["analyses"]["transcript"]["summary"]["word_count"],
        10
    );

    let captioned = client.tool(
        "recipe_run",
        json!({
            "recipe": "caption",
            "options": {"words_per_caption": 3, "style": "karaoke", "max_words": 9}
        }),
    );
    assert_eq!(captioned["data"]["applied"], true);
    assert_eq!(captioned["data"]["verified"], true);
    assert!(captioned["data"]["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|receipt| receipt["verified"] == true));

    let reframed = client.tool(
        "recipe_run",
        json!({"recipe": "vertical-reframe", "options": {"focus_x": 0.5}}),
    );
    assert_eq!(reframed["data"]["applied"], true);
    assert_eq!(reframed["data"]["verified"], true);

    let qc = client.tool("qc_report", json!({}));
    assert_eq!(qc["data"]["passed"], true, "qc: {qc}");

    let summary = client.tool("project_summary", json!({}));
    assert_eq!(summary["data"]["sequence"]["width"], 1080);
    assert_eq!(summary["data"]["sequence"]["height"], 1920);
    let timeline = client.tool("timeline_get", json!({"detail": "full"}));
    assert_eq!(timeline["data"]["captions"].as_array().unwrap().len(), 4);
    let effects = timeline["data"]["tracks"][0]["clips"][0]["effects"]
        .as_array()
        .unwrap();
    assert!(effects
        .iter()
        .any(|effect| effect.as_str() == Some("transform")));

    let output = root.join("vertical.mp4");
    let started = client.tool(
        "render_start",
        json!({"output": output.display().to_string(), "crf": 30, "preset": "ultrafast"}),
    );
    let job_id = started["data"]["job_id"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(180);
    let job = loop {
        let status = client.tool("job_status", json!({"job_id": job_id}));
        let state = status["data"]["job"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if matches!(state.as_str(), "done" | "failed" | "cancelled") {
            break status["data"]["job"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "render timed out in state {state}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(job["status"], "done", "job: {job}");
    assert_eq!(job["result"]["width"], 1080);
    assert_eq!(job["result"]["height"], 1920);
    assert_eq!(job["result"]["frames"], 15);
    assert!(output.is_file());

    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,codec_name",
            "-of",
            "default=noprint_wrappers=1",
            output.to_str().unwrap(),
        ])
        .output()
        .expect("ffprobe must be installed");
    assert!(probe.status.success());
    let probe_text = String::from_utf8_lossy(&probe.stdout);
    assert!(probe_text.contains("width=1080"), "probe: {probe_text}");
    assert!(probe_text.contains("height=1920"), "probe: {probe_text}");
    assert!(
        probe_text.contains("codec_name=h264"),
        "probe: {probe_text}"
    );

    let receipts = client.tool("history_list", json!({"limit": 20}));
    assert!(receipts["data"]["total"].as_u64().unwrap() >= 4);
    client.finish();
}
