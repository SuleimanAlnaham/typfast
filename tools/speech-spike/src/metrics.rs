use typefast_speech::engine::Report;

fn edit_distance<T: Eq>(reference: &[T], output: &[T]) -> usize {
    let mut row: Vec<_> = (0..=output.len()).collect();
    for (i, x) in reference.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in output.iter().enumerate() {
            let old = row[j + 1];
            row[j + 1] = (old + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(x != y));
            diagonal = old;
        }
    }
    row[output.len()]
}

fn normalized(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            '\u{0640}' | '\u{064b}'..='\u{065f}' | '\u{0670}' | '\'' | '’' => None,
            _ if c.is_alphanumeric() => Some(c),
            _ => Some(' '),
        })
        .collect()
}

fn errors(lang: &str, reference: &str, output: &str) -> (usize, usize) {
    let a = normalized(reference);
    let b = normalized(output);
    if lang == "ar" {
        let chars = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<Vec<_>>();
        let a = chars(&a);
        (edit_distance(&a, &chars(&b)), a.len())
    } else {
        let a = a.split_whitespace().collect::<Vec<_>>();
        (
            edit_distance(&a, &b.split_whitespace().collect::<Vec<_>>()),
            a.len(),
        )
    }
}

pub fn summary(r: &Report, expected: &str, reference: &str) -> String {
    let (live, n) = errors(expected, reference, &r.streamed);
    let (batch, _) = errors(expected, reference, &r.batch);
    let metric = if expected == "ar" { "CER" } else { "WER" };
    let score = r.score.map_or("manual".to_owned(), |s| format!("{s:.4}"));
    let early = r.early.as_deref().unwrap_or("deferred");
    let mismatch = early != "deferred" && early != r.lang;
    let review = mismatch
        || (!expected.is_empty() && r.lang != expected)
        || r.score.is_some_and(|p| p < 0.6)
        || (n > 0 && live.max(batch) >= n);
    let mut line = format!(
        "expected={expected} early={early} final={} score={score} review={review} audio={:.2}s partials={} release={:.1}ms batch_decode={:.1}ms",
        r.lang, r.seconds, r.partials, r.release_ms, r.batch_ms
    );
    if n > 0 {
        line.push_str(&format!(
            " live_{metric}={live}/{n} ({:.1}%) batch_{metric}={batch}/{n} ({:.1}%)",
            100. * live as f64 / n as f64,
            100. * batch as f64 / n as f64
        ));
    }
    line
}

#[test]
fn reference_metrics() {
    assert_eq!(errors("ar", "مَرْحَبًا، بالعالم", "مرحبا بالعالم."), (0, 12));
    assert_eq!(errors("en", "It's a test", "its test."), (1, 3));
    assert_eq!(errors("en", "one two", "one three four"), (2, 2));
    assert_eq!(errors("ar", "سلام", "سلم"), (1, 4));
}
