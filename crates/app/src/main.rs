//! Cowriter: free, on-device AI autocomplete for any app.

mod engine;
#[cfg(target_os = "macos")]
mod macos;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("cowriter=info"))
        .init();
    let config = match cowriter_core::Config::load_or_create() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Could not read the config file: {e}");
            std::process::exit(1);
        }
    };
    if let Some(path) = cowriter_core::Config::path() {
        log::info!("config: {}", path.display());
    }
    #[cfg(target_os = "macos")]
    macos::check_permissions();

    if config.backend.kind == cowriter_core::BackendKind::BuiltIn {
        if let Err(e) = ensure_model(&config.backend.built_in_model) {
            eprintln!("Could not get the model: {e}");
            std::process::exit(1);
        }
    } else {
        log::info!(
            "model: {:?} {} at {}",
            config.backend.kind,
            config.backend.model,
            config.backend.url
        );
    }

    let engine = match engine::Engine::new(config) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("Could not start the model: {e}");
            std::process::exit(1);
        }
    };

    #[cfg(target_os = "macos")]
    macos::run(engine);

    #[cfg(not(target_os = "macos"))]
    {
        drop(engine);
        eprintln!("Cowriter runs on macOS for now. Windows and Linux support is in progress.");
        std::process::exit(2);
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
