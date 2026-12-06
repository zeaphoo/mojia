use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mojia_ime_config::Config;
use mojia_ime_core::{Dictionary, DictionarySet};
use mojia_ime_session::Session;

fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/mojia/ime")
}

fn main() {
    let dir = data_dir();
    let primary = Dictionary::load(
        &dir.join("rime_ice.prism.bin"),
        &dir.join("rime_ice.table.bin"),
    )
    .expect("primary dict");
    let set = DictionarySet::single(Arc::new(primary));
    let config = Config::load_from(
        &PathBuf::from(std::env::var("HOME").unwrap()).join(".config/mojia/ime/config.yaml"),
    )
    .unwrap_or_default();
    println!("full_punct={} full_width={}", config.full_punct(), config.full_width());

    let mut session = Session::new(Some(Arc::new(set)), None, None, Arc::new(Mutex::new(config)));

    let keys: Vec<(u32, &str)> = vec![
        (b's' as u32, "s"),
        (b'p' as u32, "p"),
        (b'[' as u32, "["),
        (0xFF08, "Backspace"),
        (0xFF08, "Backspace"),
        (0xFF08, "Backspace"),
        (b'a' as u32, "a"),
    ];
    for (keyval, label) in keys {
        let t = Instant::now();
        let action = session.key(keyval, 0, true);
        let key_time = t.elapsed();
        let t = Instant::now();
        let view = session.view();
        let view_time = t.elapsed();
        println!(
            "{label:<10} key={:>9.3}ms view={:>9.3}ms preedit={:?} items={:?}",
            key_time.as_secs_f64() * 1e3,
            view_time.as_secs_f64() * 1e3,
            view.preedit,
            &view.items[..view.items.len().min(4)]
        );
        let _ = action;
    }
}
