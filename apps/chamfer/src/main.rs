use chamfer_time::FrameRate;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ui-script") {
        return match chamfer_ui::desktop::run_ui_script(&args[1..]) {
            Ok(summary) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_owned())
                );
                if summary.get("error").is_some_and(|error| !error.is_null()) {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(err) => {
                eprintln!("ui-script failed: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if args.is_empty() || args[0] == "--gui" {
        let mut options = chamfer_ui::DesktopOptions::default();
        let mut index = if args.is_empty() { 0 } else { 1 };
        while index < args.len() {
            let next = |index: &mut usize| -> Option<String> {
                *index += 1;
                args.get(*index).cloned()
            };
            match args[index].as_str() {
                "--project" => options.project = next(&mut index).map(PathBuf::from),
                "--name" => {
                    if let Some(value) = next(&mut index) {
                        options.name = value;
                    }
                }
                "--width" => {
                    if let Some(value) = next(&mut index) {
                        options.width = value.parse().unwrap_or(options.width);
                    }
                }
                "--height" => {
                    if let Some(value) = next(&mut index) {
                        options.height = value.parse().unwrap_or(options.height);
                    }
                }
                "--fps" => {
                    if let Some(value) = next(&mut index) {
                        options.fps = value.parse::<FrameRate>().unwrap_or(options.fps);
                    }
                }
                "--port" => {
                    if let Some(value) = next(&mut index) {
                        options.port = value.parse().unwrap_or(0);
                    }
                }
                "--agent" => options.agent_spec = next(&mut index),
                "--create" => {}
                _ => {}
            }
            index += 1;
        }
        return match chamfer_ui::desktop::run_native(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("desktop app failed: {err}");
                ExitCode::FAILURE
            }
        };
    }
    chamfer_cli::run_cli()
}
