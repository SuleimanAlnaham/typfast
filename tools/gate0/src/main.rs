#[cfg(not(all(windows, target_arch = "x86_64", target_env = "msvc")))]
compile_error!("Gate 0 requires x86_64-pc-windows-msvc");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "desktop")]
    {
        let _client = reqwest::blocking::Client::builder()
            .https_only(true)
            .build()?;
        tracing::info!("HTTPS client initialized offline");
    }
    #[cfg(feature = "desktop")]
    println!(
        "Tauri {} | audio host {:?}",
        tauri::VERSION,
        cpal::default_host().id()
    );
    // SAFETY: GetCurrentProcessId has no preconditions.
    assert_ne!(
        unsafe { windows::Win32::System::Threading::GetCurrentProcessId() },
        0
    );
    assert_eq!(tinyasr::version(), 10);
    if let Some(directory) = std::env::args_os().nth(1) {
        for name in
            typefast_artifacts::load(std::path::Path::new(&directory), tinyasr::version())?.keys()
        {
            println!("Verified {name}");
        }
    }
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE VIRTUAL TABLE probe USING fts5(body);
                      INSERT INTO probe VALUES ('العربية English');",
    )?;
    for term in ["العربية", "English"] {
        let hits: i64 = db.query_row(
            "SELECT count(*) FROM probe WHERE probe MATCH ?1",
            [term],
            |row| row.get(0),
        )?;
        assert_eq!(hits, 1);
    }
    println!(
        "Windows x64 MSVC | TinyASR API {} | bundled SQLite {} | Arabic and English FTS5 OK",
        tinyasr::version(),
        rusqlite::version()
    );
    Ok(())
}
