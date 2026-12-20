//! Cowriter: free, on-device AI autocomplete for any app.

mod engine;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod style;

fn main() {
    init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match cowriter_core::Config::load_or_create() {
        Ok(c) => c,
        Err(e) => fatal("Could not read the Cowriter settings file.", &e),
    };
    if let Some(path) = cowriter_core::Config::path() {
        log::info!("config: {}", path.display());
    }
    #[cfg(target_os = "macos")]
    macos::check_permissions();

    let download_only = args.iter().any(|a| a == "--download-model");
    #[cfg(not(target_os = "macos"))]
    let ibus = args.iter().any(|a| a == "--ibus");
    #[cfg(not(target_os = "macos"))]
    if !ibus && !download_only {
        eprintln!(
            "Cowriter on Linux runs as a GNOME input source.\n\
             Install it with: ./scripts/install-linux.sh"
        );
        std::process::exit(2);
    }

    if config.backend.kind == cowriter_core::BackendKind::BuiltIn {
        if let Err(e) = ensure_model(&config.backend.built_in_model) {
            fatal("Cowriter could not download its model.", &e);
        }
    } else {
        log::info!(
            "model: {:?} {} at {}",
            config.backend.kind,
            config.backend.model,
            config.backend.url
        );
    }

    if download_only {
        println!("The Cowriter model is ready.");
        return;
    }

    #[cfg(target_os = "linux")]
    linux::ibus::run(config);

    #[cfg(not(target_os = "linux"))]
    let engine = match engine::Engine::new(config) {
        Ok(e) => e,
        Err(e) => fatal("Cowriter could not start its model.", &e),
    };

    #[cfg(target_os = "macos")]
    macos::run(engine);

    #[cfg(target_os = "windows")]
    {
        drop(engine);
        eprintln!("Cowriter does not run on Windows yet.");
        std::process::exit(2);
    }
}

/// Logs to the terminal, or to a file when started as an app
/// (`~/Library/Logs/Cowriter/cowriter.log` on macOS).
fn init_logging() {
    use std::io::IsTerminal;
    let mut builder = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("cowriter=info,cowriter_llm=info"),
    );
    if !std::io::stderr().is_terminal() {
        let dir = if cfg!(target_os = "macos") {
            dirs::home_dir().map(|h| h.join("Library/Logs/Cowriter"))
        } else {
            dirs::data_local_dir().map(|d| d.join("cowriter/logs"))
        };
        if let Some(dir) = dir {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("cowriter.log"))
            {
                builder.target(env_logger::Target::Pipe(Box::new(file)));
            }
        }
    }
    builder.init();
}

/// Shows a fatal error (a dialog when running as a Mac app) and exits.
fn fatal(title: &str, message: &str) -> ! {
    #[cfg(target_os = "macos")]
    macos::fail(title, message);
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("{title} {message}");
        std::process::exit(1);
    }
}

/// Downloads the built-in model on first run, showing progress in the terminal.
fn ensure_model(name: &str) -> Result<(), String> {
    use std::io::Write;
    let mut announced = false;
    let path = cowriter_llm::models::ensure(name, |done, total| {
        if !announced {
            println!(
                "Downloading the Cowriter model ({:.1} GB, one time only)...",
                total as f64 / 1e9
            );
            announced = true;
        }
        let pct = (done * 100).checked_div(total).unwrap_or(0);
        print!(
            "\r  {pct:>3}%  {:.0} / {:.0} MB",
            done as f64 / 1e6,
            total as f64 / 1e6
        );
        let _ = std::io::stdout().flush();
    })?;
    if announced {
        println!();
    }
    log::info!("model: {}", path.display());
    Ok(())
}
