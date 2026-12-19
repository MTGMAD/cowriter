//! Downloads the light built-in model and runs real completions through it.
//! Slow and needs the network, so it only runs with `cargo test -- --ignored`.

use cowriter_core::{clean_continuation, prompt, BackendConfig, BackendKind};

#[test]
#[ignore]
fn light_model_downloads_and_completes() {
    let path = cowriter_llm::models::ensure("light", |_, _| {}).expect("download");
    assert!(path.is_file());

    let cfg = BackendConfig {
        kind: BackendKind::BuiltIn,
        built_in_model: "light".into(),
        ..Default::default()
    };
    let completer = cowriter_llm::from_config(&cfg).expect("load model");

    assert!(completer.raw_continuation());
    for text in [
        "Thank you so much for your ",
        "The meeting has been moved to next Tues",
        "I will send you the rep",
    ] {
        let req = prompt::build(text, 1500, 8, None);
        let t = std::time::Instant::now();
        let raw = completer.complete(&req).expect("complete");
        let took = t.elapsed();
        let cleaned = clean_continuation(&req.full_text, &raw, 8);
        println!("{text:?} -> raw {raw:?} -> shown {cleaned:?} in {took:?}");
        assert!(!raw.trim().is_empty(), "empty reply for {text:?}");
    }

    // A second, longer request reuses the cached prefix.
    let t = std::time::Instant::now();
    let req = prompt::build("Thank you so much for your help with the ", 1500, 8, None);
    let raw = completer.complete(&req).expect("complete");
    println!("cached follow-up in {:?}: {raw:?}", t.elapsed());
}
