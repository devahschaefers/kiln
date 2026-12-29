//! The diagnosed messages in a private render corpus (`$FLINT_CORPUS/known-cases.jsonl`)
//! must lay out with content and read no worse than as designed. Passes without checking
//! anything when `FLINT_CORPUS` isn't set, so the public repo carries the test and no mail.

use flint_html::{Appearance, MailDocument, RenderOptions, APP_GROUND, PAPER_GROUND};

#[test]
fn known_cases_render_readably() {
    let Some(corpus) = std::env::var_os("FLINT_CORPUS").map(std::path::PathBuf::from) else {
        eprintln!("FLINT_CORPUS not set; skipping");
        return;
    };
    let Ok(list) = std::fs::read_to_string(corpus.join("known-cases.jsonl")) else {
        eprintln!("no known-cases.jsonl; skipping");
        return;
    };
    let ids: Vec<String> = list
        .lines()
        .filter_map(|l| l.split("\"id\"").nth(1))
        .filter_map(|rest| rest.split('"').nth(1).map(str::to_string))
        .collect();
    assert!(!ids.is_empty());
    for id in ids {
        let html = String::from_utf8_lossy(&std::fs::read(corpus.join("html").join(format!("{id}.html"))).unwrap()).into_owned();
        // No fetcher: nothing leaves the machine
        let opts = RenderOptions { width: 700.0, scale: 1.0, fetch: None, parts: None, appearance: Appearance::Adaptive };
        let mut doc = MailDocument::new(&html, &opts).unwrap();
        let painted = doc.paint().unwrap();
        let audit = doc.audit(if painted.paper { PAPER_GROUND } else { APP_GROUND });
        assert!(painted.height > 100.0, "{id}: laid out {}px tall", painted.height);
        assert!(audit.visible_chars > 100, "{id}: {} characters shown", audit.visible_chars);
        // No worse than the sender's own design (text it hides on purpose stays hidden)
        let designed = MailDocument::new(&html, &RenderOptions { appearance: Appearance::Original, ..opts }).unwrap();
        let designed_low = designed.audit(PAPER_GROUND).low_contrast_chars;
        assert!(
            audit.low_contrast_chars <= designed_low,
            "{id}: {} characters read badly, {designed_low} as designed",
            audit.low_contrast_chars
        );
    }
}
