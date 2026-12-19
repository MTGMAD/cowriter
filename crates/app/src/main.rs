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
    log::info!(
        "model: {:?} {} at {}",
        config.backend.kind,
        config.backend.model,
        config.backend.url
    );

    #[cfg(target_os = "macos")]
    macos::run(config);

    #[cfg(not(target_os = "macos"))]
    {
        let _ = engine::Engine::new(config);
        eprintln!("Cowriter runs on macOS for now. Windows and Linux support is in progress.");
        std::process::exit(2);
    }
}
