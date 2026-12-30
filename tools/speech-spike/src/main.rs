use typefast_speech::{audio, engine};
mod metrics;

use anyhow::{Context, Result, bail, ensure};
use engine::{Engine, Report};
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::Path,
    sync::mpsc,
    time::Instant,
};

const PROMPTS: [(&str, &str); 2] = [
    (
        "ar",
        "صباح الخير، أريد أن أرسل التقرير إلى فريق العمل قبل الاجتماع غدا.",
    ),
    (
        "en",
        "Please send the updated project report to the team before the meeting tomorrow morning.",
    ),
];

fn report(r: &Report, expected: &str, reference: &str) -> String {
    let line = metrics::summary(r, expected, reference);
    println!("{line}");
    if r.peak >= 0.999 {
        eprintln!("Possible clipping. Lower the microphone volume.")
    }
    if r.peak < 0.02 {
        eprintln!("Very low level. Move closer to the microphone.")
    }
    if io::stdout().is_terminal() {
        println!("Live   {}\nBatch  {}", r.streamed, r.batch);
        if r.early.as_ref().is_some_and(|x| x != &r.lang) {
            println!("Language changed. Review the batch result before using it.");
        }
    }
    line
}

fn enter(keys: &audio::Keys) -> Result<()> {
    let (_, s) = keys.recv().context("Console closed")?;
    ensure!(s != "q", "Cancelled");
    Ok(())
}

fn console(engine: &Engine, manual: Option<&str>, prompts: &[(&str, &str)]) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Open an interactive console for microphone testing"
    );
    let (tx, keys) = mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if tx.send((Instant::now(), line.trim().to_owned())).is_err() {
                break;
            }
        }
    });
    let mut output = if !prompts.is_empty() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let path = env::current_exe()?
            .with_file_name(format!("gate1-{ts}-{}.metrics", std::process::id()));
        Some(std::fs::File::create_new(path)?)
    } else {
        None
    };
    println!(
        "TypeFast  /  Speech check\nAudio stays in memory. Press Enter to start, then Enter to stop. Type q and Enter to exit."
    );
    let prompts = if !prompts.is_empty() {
        prompts
    } else {
        &[("", "")][..]
    };
    for &(lang, prompt) in prompts {
        loop {
            println!("\n{lang}   {prompt}\nPress Enter when ready and wait for LISTENING.");
            enter(&keys)?;
            match audio::microphone(engine.recording(manual)?, &keys) {
                Ok(r) => {
                    let line = report(&r, lang, prompt);
                    if let Some(f) = &mut output {
                        writeln!(f, "{line}")?
                    }
                    break;
                }
                Err(e) if e.to_string() == "Cancelled" => return Ok(()),
                Err(e) => eprintln!("{e}. Press Enter to retry or type q and Enter to quit."),
            }
        }
    }
    println!("Done. Press Enter to close.");
    enter(&keys)
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() >= 2,
        "Usage: typefast-speech-spike MODELS guided [ar|en] | mic [ar|en] | wav FILE.wav ar|en REFERENCE.txt [runs]"
    );
    let start = Instant::now();
    let engine = Engine::load(Path::new(&args[0]))?;
    println!(
        "Verified and loaded both packs, VAD and TinyLID in {:.0} ms",
        start.elapsed().as_secs_f64() * 1000.
    );
    match args[1].as_str() {
        "guided" if args.len() == 2 => console(&engine, None, &PROMPTS),
        "guided" if args.len() == 3 => {
            let prompt = PROMPTS
                .iter()
                .find(|(lang, _)| *lang == args[2])
                .context("Choose ar or en")?;
            console(&engine, None, std::slice::from_ref(prompt))
        }
        "mic" if args.len() <= 3 => console(&engine, args.get(2).map(String::as_str), &[]),
        "wav" if (5..=6).contains(&args.len()) => {
            ensure!(matches!(args[3].as_str(), "ar" | "en"), "Expected ar or en");
            let path = Path::new(&args[2]);
            let samples = audio::wav(path)?;
            let reference = std::fs::read_to_string(&args[4])?;
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let reference = reference
                .lines()
                .find_map(|l| l.strip_prefix(id)?.strip_prefix(' '))
                .unwrap_or(&reference);
            ensure!(
                !reference.trim().is_empty() && reference.chars().count() <= 2000,
                "Use one short reference per clip"
            );
            let runs = args
                .get(5)
                .map(|s| s.parse::<usize>())
                .transpose()?
                .unwrap_or(1);
            ensure!((1..=100).contains(&runs), "Use 1–100 runs");
            for _ in 0..runs {
                let r = audio::replay(engine.recording(None)?, &samples)?;
                report(&r, &args[3], reference);
            }
            Ok(())
        }
        _ => bail!("Choose guided, mic [ar|en], or wav FILE ar|en REFERENCE [runs]"),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[test]
#[ignore = "requires local model gzip files and FLEURS test clips"]
fn offline_language_switching() -> Result<()> {
    let dir = std::path::PathBuf::from(
        env::var_os("TYPEFAST_FIXTURES").context("Set TYPEFAST_FIXTURES")?,
    );
    let engine = Engine::load(&dir)?;
    for manual in [None, Some("en")] {
        let mut quiet = engine.recording(manual)?;
        quiet.push(&vec![0.; 32000])?;
        assert!(
            quiet
                .finish(Instant::now())
                .is_err_and(|e| e.to_string().starts_with("No speech"))
        );
    }
    for (file, lang) in [
        ("ar_eg_0000.wav", "ar"),
        ("en_us_0000.wav", "en"),
        ("ar_eg_0000.wav", "ar"),
    ] {
        let audio = audio::wav(&dir.join(file))?;
        let mut turn = engine.recording(None)?;
        for block in audio.chunks(1600) {
            turn.push(block)?;
        }
        let r = turn.finish(Instant::now())?;
        assert_eq!(r.early.as_deref(), Some(lang));
        assert_eq!(r.lang, lang);
        assert!(r.partials > 0 && !r.streamed.is_empty() && !r.batch.is_empty());
    }
    Ok(())
}
