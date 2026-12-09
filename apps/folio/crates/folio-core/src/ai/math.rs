//! Mathematics in answers, made ready for the Markdown view. Models write TeX four ways:
//! `$…$` and `\(…\)` inline, `$$…$$` and `\[…\]` displayed. The view's Markdown parser knows
//! `$…$` inline and a `$$` block on lines of its own, and draws both as typeset formulas
//! (folio-math), so the other forms are rewritten into those. A `$` that isn't math (prices:
//! "$5 and $10") is escaped, since the parser would otherwise take it for a formula: an opening
//! `$` must touch its formula and the closing one must not be followed by a digit, as in Pandoc.
//! Code spans and fences are left alone. A formula that can't be typeset (`readable` says so)
//! shows as its source, exactly as the model wrote it, in a code span that wraps with the line.
//! [`tex`] gives a formula's plain-text reading, for screen readers; a copy is the TeX itself.

/// Whether a formula (its TeX, and whether it's a display) can be typeset
pub type Readable<'a> = &'a dyn Fn(&str, bool) -> bool;

/// `md` with its math in the forms the Markdown view draws. `streaming`: `md` is an answer still
/// arriving, so a display not yet closed is left out until it is (drawn half written, it would
/// only fail)
pub fn render(md: &str, streaming: bool) -> String {
    render_checked(md, streaming, &|_, _| true)
}

/// [`render`], with the formulas `readable` refuses shown as their source.
///
/// A display spanning lines opens only with `$$` or `\[` at the start of a line, closes on a
/// later line, and never crosses a blank line: anything else is text, so a stray `$$` in prose
/// (or `$x$$y$`) can't take the rest of the answer with it (VERIFY-CLEAN2 M-1). While the
/// answer streams, an open display and an unclosed `$$`, `\[` or `\(` on the line still arriving
/// wait for their end, but never past a blank line or the line's end.
pub fn render_checked(md: &str, streaming: bool, readable: Readable<'_>) -> String {
    let mut out = String::with_capacity(md.len() + 16);
    let lines: Vec<&str> = md.split_inclusive('\n').collect();
    let mut fence: Option<&str> = None;
    // A line whose opener turned out not to open a display
    let mut not_open = usize::MAX;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_start();
        if let Some(f) = fence {
            out.push_str(line);
            if t.starts_with(f) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            out.push_str(line);
            i += 1;
            continue;
        }
        // A blockquote: its lines without their markers, made ready as an answer of their own and
        // quoted again, so a display in a quote is drawn (VERIFY-CLEAN3 N-1)
        if quoted(line).is_some() {
            let mut inner = String::new();
            let mut j = i;
            while let Some(rest) = lines.get(j).and_then(|l| quoted(l)) {
                inner.push_str(rest);
                j += 1;
            }
            for l in render_checked(&inner, streaming && j == lines.len(), readable).split_inclusive('\n') {
                if l.trim().is_empty() {
                    out.push('>');
                    out.push_str(&l[l.trim_end_matches(['\n', '\r']).len()..]);
                } else {
                    out.push_str("> ");
                    out.push_str(l);
                }
            }
            i = j;
            continue;
        }
        // A display opening at the start of this line and closing on a later one
        let opens = [("$$", "$$"), ("\\[", "\\]")].into_iter().find(|(o, c)| t.starts_with(o) && !t[2..].contains(c));
        if let (Some((open, close)), true) = (opens, i != not_open) {
            let mut body = t[2..].to_string();
            let mut j = i + 1;
            let mut end = None;
            while j < lines.len() && !lines[j].trim().is_empty() {
                if let Some(e) = lines[j].find(close) {
                    end = Some(e);
                    break;
                }
                body.push_str(lines[j]);
                j += 1;
            }
            match end {
                // Prose between stray dollars, not a formula (VERIFY-CLEAN3 L-1), or a price after
                // the second pair: text, as written
                _ if prose(&body) => not_open = i,
                Some(e) if open == "$$" && price(&lines[j][e + 2..]) => not_open = i,
                Some(e) => {
                    body.push_str(&lines[j][..e]);
                    let rest = &lines[j][e + close.len()..];
                    if readable(body.trim(), true) {
                        let (p, n) = closing_punct(rest);
                        block(&format!("{}{p}", body.trim_end()), &mut out);
                        inline_line(&rest[after_block(rest.as_bytes(), n)..], &mut out, readable);
                    } else {
                        source(&format!("{open}{body}{close}"), &mut out);
                        inline_line(rest, &mut out, readable);
                    }
                    i = j + 1;
                }
                // Still arriving: wait for the end
                None if streaming && j == lines.len() => break,
                // A lone opener: text
                None if body.trim().is_empty() => not_open = i,
                // Never closed (the answer stopped or failed inside it, or a blank line came
                // first): the formula as written, which Markdown would otherwise eat parts of
                // (VERIFY-CLEAN3 L-2)
                None => {
                    source(&format!("{open}{body}"), &mut out);
                    if lines[j - 1].ends_with('\n') {
                        out.push('\n');
                    }
                    i = j;
                }
            }
            continue;
        }
        // The line still arriving: an opener with no end yet waits for it (on this line only)
        let line = if streaming && i + 1 == lines.len() && !line.ends_with('\n') { pending(line) } else { line };
        inline_line(line, &mut out, readable);
        i += 1;
    }
    out
}

/// A blockquote's line without its marker (`> `, after at most three spaces)
fn quoted(line: &str) -> Option<&str> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    let rest = t.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// The part of a line still arriving that can be shown now: up to a `$$`, `\[` or `\(` (outside
/// code) whose end hasn't come yet
fn pending(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    let mut code = false;
    while i < b.len() {
        match b[i] {
            b'`' => code = !code,
            b'\\' if !code && b.get(i + 1) == Some(&b'$') => i += 1,
            b'\\' if !code && matches!(b.get(i + 1), Some(b'(') | Some(b'[')) => {
                let close = if b[i + 1] == b'(' { "\\)" } else { "\\]" };
                match line[i + 2..].find(close) {
                    Some(e) => i += 2 + e + 1,
                    None => return &line[..i],
                }
            }
            b'$' if !code && b.get(i + 1) == Some(&b'$') => match line[i + 2..].find("$$") {
                Some(e) => i += 2 + e + 1,
                None => return &line[..i],
            },
            _ => {}
        }
        i += 1;
    }
    line
}

/// A formula that can't be typeset, as the model wrote it: a code span (on one line; a fence
/// longer than any run of backticks in it)
fn source(src: &str, out: &mut String) {
    let src = src.trim().replace(['\r', '\n'], " ");
    let mut longest = 0;
    let mut run = 0;
    for c in src.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let pad = if src.starts_with('`') || src.ends_with('`') { " " } else { "" };
    out.push_str(&fence);
    out.push_str(pad);
    out.push_str(&src);
    out.push_str(pad);
    out.push_str(&fence);
}

/// A display as a `$$` block on lines of its own
fn block(body: &str, out: &mut String) {
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
    }
    out.push_str("$$\n");
    out.push_str(body);
    out.push_str("\n$$\n\n");
}

fn inline_line(line: &str, out: &mut String, readable: Readable<'_>) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut code = false;
    // Where the last inline formula ended in `out`: one right after it joins it (`$x$$y$` is
    // `$x y$`, as TeX sets it), since the view would read the `$$` between them as a display
    let mut joined = usize::MAX;
    let mut inline = |body: &str, out: &mut String| {
        if out.len() == joined && out.ends_with('$') {
            out.pop();
            out.push(' ');
            out.push_str(&body.trim().replace('\n', " "));
            out.push('$');
        } else {
            inline(body, out);
        }
        joined = out.len();
    };
    while i < line.len() {
        let c = b[i];
        if c == b'`' {
            code = !code;
        } else if !code && c == b'\\' && b.get(i + 1) == Some(&b'$') {
            out.push_str(DOLLAR);
            i += 2;
            continue;
        } else if !code && c == b'\\' && matches!(b.get(i + 1), Some(b'(') | Some(b'[')) {
            let (close, display) = if b[i + 1] == b'(' { ("\\)", false) } else { ("\\]", true) };
            if let Some(e) = line[i + 2..].find(close) {
                let body = line[i + 2..i + 2 + e].trim();
                // An escaped bracket ("\[1\]", as models write reference numbers in Markdown)
                // or prose: text, as written (VERIFY-CLEAN3 L-3)
                if display && (body.chars().all(|c| c.is_ascii_digit() || matches!(c, ' ' | ',' | '-' | '\u{2013}')) || prose(body)) {
                    out.push_str(&line[i..i + 2]);
                    i += 2;
                    continue;
                }
                if !body.is_empty() {
                    if !readable(body, display) {
                        source(&line[i..i + 2 + e + 2], out);
                        i += 2 + e + 2;
                        continue;
                    }
                    i += 2 + e + 2;
                    if display {
                        let (p, n) = closing_punct(&line[i..]);
                        block(&format!("{body}{p}"), out);
                        i = after_block(b, i + n);
                    } else {
                        inline(body, out);
                    }
                    continue;
                }
            }
        } else if !code && c == b'$' {
            let display = b.get(i + 1) == Some(&b'$');
            let open = if display { 2 } else { 1 };
            let rest = &line[i + open..];
            let close = if display { rest.find("$$") } else { find_inline_close(rest) };
            // "$$ twice $$" in a sentence is prose, not a display (VERIFY-CLEAN3 L-1); nor is
            // "from $$20 to $$30", whose second pair is a price (VERIFY-CLEAN5 N-6)
            let close = close.filter(|&e| !(display && (prose(&rest[..e]) || price(&rest[e + 2..]))));
            // A display that never closes on this line (the answer stopped inside it): as
            // written, not eaten by Markdown (VERIFY-CLEAN3 L-2)
            if display && close.is_none() && !rest.trim().is_empty() && !prose(rest) && !rest.contains('$') && !price(rest) {
                source(line[i..].trim_end_matches(['\r', '\n']), out);
                out.push_str(&line[line.trim_end_matches(['\r', '\n']).len()..]);
                return;
            }
            if let Some(e) = close {
                let body = &rest[..e];
                let ok = !body.trim().is_empty() && (display || (!body.starts_with(' ') && !body.ends_with(' ')));
                if ok && !readable(body.trim(), display) {
                    source(&line[i..i + open + e + open], out);
                    i += open + e + open;
                    continue;
                }
                if ok {
                    i += open + e + open;
                    if display {
                        let (p, n) = closing_punct(&line[i..]);
                        block(&format!("{}{p}", body.trim_end()), out);
                        i = after_block(b, i + n);
                    } else {
                        inline(body, out);
                    }
                    continue;
                }
            }
            // Not math: a price, or a lone dollar
            out.push_str(if display { DOLLARS } else { DOLLAR });
            i += open;
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// Whether what sits between a pair of `$$` (or `\[ \]`) reads as sentences, not a formula
/// (VERIFY-CLEAN3 L-1, VERIFY-CLEAN4 M-1). Words are no sign of prose on their own: models name
/// variables with them ("Attention(Q, K, V) = softmax(…)", "Precision = TP / (TP + FP)"). What
/// gives prose away is words set apart by blanks, as a writer separates them: TeX ignores those
/// blanks, so "width times height" would set as one run of italic letters. Two such pairs of words
/// (two letters or more, one of them three) are prose; so is one, or a lone word of three letters,
/// with no TeX in sight ("$$ twice $$").
///
/// A phrase that an operator stands beside is a quantity's name, not a sentence, when its words
/// are capitalised ("Net Income = Revenue − Total Expenses") or the formula is plainly TeX
/// ("tokens per second = \frac{…}{…}"), and its pairs don't count (VERIFY-CLEAN5 L-3);
/// "Area = width times height" is still prose. Commands, their arguments and scripts are skipped
/// (`\text{for all } x`). Whether a formula can be typeset at all is `readable`'s to say; this
/// only keeps sentences out of it.
fn prose(body: &str) -> bool {
    let c: Vec<char> = body.chars().collect();
    let tex = body.contains(['\\', '^', '_', '=', '{', '}', '+', '*', '/', '<', '>', '|', '(', ')', '[', ']']);
    let strong = body.contains(['\\', '^', '_', '{']);
    let operator = |ch: char| matches!(ch, '=' | '+' | '-' | '*' | '/' | '<' | '>' | '\\' | '−' | '×' | '·' | '≤' | '≥' | '≈');
    /// The words since the last thing that isn't a blank or a sentence's punctuation
    #[derive(Default)]
    struct Phrase {
        pairs: usize,
        capitalised: bool,
        after_operator: bool,
    }
    let mut pairs = 0;
    let mut longest = 0;
    let mut run = 0;
    let mut capital = false;
    // The word before, while only blanks and a comma or stop follow it
    let mut last: Option<usize> = None;
    let mut phrase = Phrase { capitalised: true, ..Default::default() };
    let mut end_word = |run: &mut usize, last: &mut Option<usize>, phrase: &mut Phrase, capital: bool| {
        if *run == 0 {
            return;
        }
        if last.is_some_and(|p| p >= 2 && *run >= 2 && p.max(*run) >= 3) {
            phrase.pairs += 1;
        }
        phrase.capitalised &= capital;
        longest = longest.max(*run);
        *last = Some(*run);
        *run = 0;
    };
    // The phrase ends at `next` (None: the body's end); a new one starts
    let mut end_phrase = |phrase: &mut Phrase, next: Option<char>| {
        let named = phrase.after_operator || next.is_some_and(operator);
        if !(named && (phrase.capitalised || strong)) {
            pairs += phrase.pairs;
        }
        *phrase = Phrase { capitalised: true, after_operator: next.is_some_and(operator), ..Default::default() };
    };
    // Past a brace group starting at `i` (balanced), or just `i`'s character
    let skip_group = |i: usize| -> usize {
        if c.get(i) != Some(&'{') {
            return i + 1;
        }
        let mut depth = 0;
        let mut k = i;
        while k < c.len() {
            match c[k] {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return k + 1;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        k
    };
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => {
                end_word(&mut run, &mut last, &mut phrase, capital);
                end_phrase(&mut phrase, Some('\\'));
                last = None;
                i += 1;
                while i < c.len() && c[i].is_ascii_alphabetic() {
                    i += 1;
                }
                // A command's arguments: \text{…}, \begin{aligned}, \frac{…}{…}
                while c.get(i) == Some(&'{') {
                    i = skip_group(i);
                }
            }
            '^' | '_' => {
                end_word(&mut run, &mut last, &mut phrase, capital);
                end_phrase(&mut phrase, Some(c[i]));
                last = None;
                i += 1;
                // A command as the script is skipped as a command
                if c.get(i) != Some(&'\\') {
                    i = skip_group(i);
                }
            }
            ch if ch.is_alphabetic() => {
                if run == 0 {
                    capital = ch.is_uppercase();
                }
                run += 1;
                i += 1;
            }
            ch => {
                end_word(&mut run, &mut last, &mut phrase, capital);
                if !(ch.is_whitespace() || matches!(ch, ',' | '.' | ';' | ':' | '!' | '?' | '\'')) {
                    end_phrase(&mut phrase, Some(ch));
                    last = None;
                }
                i += 1;
            }
        }
    }
    end_word(&mut run, &mut last, &mut phrase, capital);
    end_phrase(&mut phrase, None);
    pairs >= 2 || (!tex && (pairs == 1 || longest >= 3))
}

/// A dollar sign that isn't a formula's, as text: escaped, then a word joiner (U+2060), which
/// keeps it on the line with what follows and marks it as a sign for a copy, which reads the
/// view's text as shown where the escape is gone (`md::plain`)
pub const DOLLAR: &str = "\\$\u{2060}";

/// Two dollars that aren't a display: two signs, never broken apart (Unicode's line breaking
/// allows a break between two `$`, VERIFY-CLEAN5 N-6)
pub const DOLLARS: &str = "\\$\u{2060}\\$\u{2060}";

/// Whether what follows a `$` is a price's figure, so the `$` can't close a formula (Pandoc's rule)
fn price(after: &str) -> bool {
    after.starts_with(|c: char| c.is_ascii_digit())
}

/// The stop or comma that ends the sentence a display closes ("…\] ." and nothing after it on
/// the line), and the bytes it takes: drawn with the formula, as TeX writers set it, rather than
/// left alone on a line of its own (VERIFY-CLEAN4 N-4)
fn closing_punct(rest: &str) -> (&str, usize) {
    let t = rest.trim_start_matches([' ', '\t']);
    let skipped = rest.len() - t.len();
    match t.chars().next() {
        Some('.' | ',' | ';' | ':') if t[1..].trim().is_empty() => (&t[..1], skipped + 1),
        _ => ("", 0),
    }
}

/// Past the blanks and the line end after a display (the block ends its own line)
fn after_block(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ') | Some(b'\t')) {
        i += 1;
    }
    if b.get(i) == Some(&b'\n') {
        i += 1;
    }
    i
}

/// Inline math as `$…$`, on one line
fn inline(body: &str, out: &mut String) {
    out.push('$');
    out.push_str(&body.trim().replace('\n', " "));
    out.push('$');
}

/// The closing `$` of inline math: not escaped, not followed by a digit, on the same line
fn find_inline_close(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'\n' => return None,
            b'$' if !b.get(i + 1).is_some_and(u8::is_ascii_digit) => return Some(i),
            _ => i += 1,
        }
    }
    None
}

const SYMBOLS: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("varepsilon", "ε"), ("zeta", "ζ"),
    ("eta", "η"), ("theta", "θ"), ("vartheta", "ϑ"), ("iota", "ι"), ("kappa", "κ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"),
    ("xi", "ξ"), ("pi", "π"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"), ("upsilon", "υ"), ("phi", "φ"), ("varphi", "φ"),
    ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"), ("Lambda", "Λ"), ("Xi", "Ξ"),
    ("Pi", "Π"), ("Sigma", "Σ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"), ("ell", "ℓ"), ("hbar", "ℏ"),
    ("times", "×"), ("cdot", "·"), ("div", "÷"), ("pm", "±"), ("mp", "∓"), ("leq", "≤"), ("le", "≤"), ("geq", "≥"), ("ge", "≥"),
    ("neq", "≠"), ("ne", "≠"), ("approx", "≈"), ("sim", "∼"), ("simeq", "≃"), ("equiv", "≡"), ("propto", "∝"), ("ll", "≪"), ("gg", "≫"),
    ("infty", "∞"), ("partial", "∂"), ("nabla", "∇"), ("sum", "∑"), ("prod", "∏"), ("int", "∫"), ("oint", "∮"), ("sqrt", "√"),
    ("in", "∈"), ("notin", "∉"), ("subset", "⊂"), ("subseteq", "⊆"), ("cup", "∪"), ("cap", "∩"), ("emptyset", "∅"),
    ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("land", "∧"), ("lor", "∨"), ("to", "→"), ("rightarrow", "→"),
    ("leftarrow", "←"), ("Rightarrow", "⇒"), ("Leftarrow", "⇐"), ("leftrightarrow", "↔"), ("iff", "⇔"), ("mapsto", "↦"),
    ("langle", "⟨"), ("rangle", "⟩"), ("dots", "…"), ("ldots", "…"), ("cdots", "⋯"), ("degree", "°"), ("circ", "∘"),
    ("prime", "′"), ("star", "⋆"), ("ast", "∗"), ("odot", "⊙"), ("otimes", "⊗"), ("oplus", "⊕"), ("perp", "⊥"), ("parallel", "∥"),
    ("quad", " "), ("qquad", "  "), ("left", ""), ("right", ""), ("big", ""), ("Big", ""), ("displaystyle", ""), ("lvert", "|"),
    ("rvert", "|"), ("vert", "|"), ("Vert", "‖"), ("lfloor", "⌊"), ("rfloor", "⌋"), ("lceil", "⌈"), ("rceil", "⌉"),
];

fn sup(c: char) -> Option<char> {
    let s = "0123456789+-=()niT";
    let u = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱᵀ";
    s.chars().position(|x| x == c).and_then(|i| u.chars().nth(i))
}

fn sub(c: char) -> Option<char> {
    let s = "0123456789+-=()aeoxijklmnprstuv";
    let u = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₒₓᵢⱼₖₗₘₙₚᵣₛₜᵤᵥ";
    s.chars().position(|x| x == c).and_then(|i| u.chars().nth(i))
}

/// A braced group at the start of `s` (or a single character): its text and the length used
fn group(s: &str) -> (String, usize) {
    let mut it = s.char_indices();
    match it.next() {
        Some((_, '{')) => {
            let mut depth = 1;
            for (i, c) in it {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return (s[1..i].to_string(), i + 1);
                        }
                    }
                    _ => {}
                }
            }
            (s[1..].to_string(), s.len())
        }
        Some((_, '\\')) => {
            let n = s[1..].find(|c: char| !c.is_ascii_alphabetic()).map_or(s.len(), |n| n + 1);
            (s[..n.max(2).min(s.len())].to_string(), n.max(2).min(s.len()))
        }
        Some((_, c)) => (c.to_string(), c.len_utf8()),
        None => (String::new(), 0),
    }
}

/// A script in Unicode super- or subscripts when every character has one, else ^(…) / _(…)
fn script(body: &str, up: bool) -> String {
    let t = tex(body);
    let map = |c: char| if up { sup(c) } else { sub(c) };
    match t.chars().map(map).collect::<Option<String>>() {
        Some(s) => s,
        None if t.chars().count() == 1 => format!("{}{t}", if up { "^" } else { "_" }),
        None => format!("{}({t})", if up { "^" } else { "_" }),
    }
}

/// TeX to Unicode text
pub fn tex(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next().unwrap_or(' ');
        match c {
            '\\' => {
                let name_len = rest[1..].find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len() - 1);
                if name_len == 0 {
                    // \, \; \! \{ \} \\ and the like
                    let next = rest[1..].chars().next().unwrap_or(' ');
                    match next {
                        ',' | ';' | ':' | ' ' => out.push(' '),
                        '{' | '}' | '$' | '%' | '&' | '#' | '_' => out.push(next),
                        '\\' => out.push_str("; "),
                        _ => {}
                    }
                    i += 1 + next.len_utf8();
                    continue;
                }
                let name = &rest[1..1 + name_len];
                i += 1 + name_len;
                match name {
                    "frac" | "dfrac" | "tfrac" => {
                        let (a, n1) = group(s[i..].trim_start());
                        i += s[i..].len() - s[i..].trim_start().len() + n1;
                        let (b, n2) = group(s[i..].trim_start());
                        i += s[i..].len() - s[i..].trim_start().len() + n2;
                        let wrap = |x: String| if x.chars().count() > 1 && x.contains([' ', '+', '-', '·', '×']) { format!("({x})") } else { x };
                        out.push_str(&format!("{}/{}", wrap(tex(&a)), wrap(tex(&b))));
                    }
                    "sqrt" => {
                        let (a, n) = group(&s[i..]);
                        i += n;
                        let a = tex(&a);
                        out.push('√');
                        if a.chars().count() > 1 {
                            out.push_str(&format!("({a})"));
                        } else {
                            out.push_str(&a);
                        }
                    }
                    // An environment's name (and an array's column spec): no words of its own;
                    // its cells read a space apart and its rows a "; " apart
                    "begin" | "end" => {
                        let (env, n) = group(&s[i..]);
                        i += n;
                        if name == "begin" && env == "array" {
                            i += group(&s[i..]).1;
                        }
                    }
                    "text" | "mathrm" | "mathbf" | "mathit" | "mathcal" | "mathbb" | "operatorname" | "boldsymbol" | "textrm" | "mbox" => {
                        if s[i..].starts_with('*') {
                            i += 1;
                        }
                        let (a, n) = group(&s[i..]);
                        i += n;
                        out.push_str(&if name.starts_with("text") || name == "mbox" { a } else { tex(&a) });
                    }
                    "hat" | "bar" | "tilde" | "vec" | "dot" | "overline" => {
                        let (a, n) = group(&s[i..]);
                        i += n;
                        let mark = match name {
                            "hat" => '\u{302}',
                            "tilde" => '\u{303}',
                            "vec" => '\u{20d7}',
                            "dot" => '\u{307}',
                            _ => '\u{304}',
                        };
                        let a = tex(&a);
                        out.push_str(&a);
                        if a.chars().count() == 1 {
                            out.push(mark);
                        }
                    }
                    // Font and size switches ("{\rm eff}") and sizing of delimiters: the
                    // letters that follow are kept as they are
                    "rm" | "it" | "bf" | "sf" | "tt" | "cal" | "mit" | "em" | "displaystyle" | "textstyle" | "scriptstyle" | "left" | "right" | "big"
                    | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "limits" | "nolimits" => {
                        if s[i..].starts_with(' ') {
                            i += 1;
                        }
                    }
                    _ => match SYMBOLS.iter().find(|(n, _)| *n == name) {
                        Some((_, u)) => out.push_str(u),
                        None => out.push_str(name),
                    },
                }
            }
            '^' | '_' => {
                let (g, n) = group(&s[i + 1..]);
                i += 1 + n;
                out.push_str(&script(&g, c == '^'));
            }
            '{' | '}' => i += 1,
            '&' => {
                out.push(' ');
                i += 1;
            }
            _ => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    // Blanks run together (around an environment's cells) read as one
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An expected answer: each `\$` in it is a dollar sign as Folio writes one ([`DOLLAR`])
    fn shown(md: &str) -> String {
        md.replace("\\$", DOLLAR)
    }

    #[test]
    fn tex_becomes_readable_unicode() {
        assert!(!tex(r"\chi^2_{\rm eff}").contains("rm"), "{}", tex(r"\chi^2_{\rm eff}"));
        assert_eq!(tex(r"{\bf x}"), "x");
        assert_eq!(tex(r"\left( a \right)"), "( a )");
        assert_eq!(tex(r"\chi^2"), "χ²");
        assert_eq!(tex(r"\alpha + \beta_i \leq \infty"), "α + βᵢ ≤ ∞");
        assert_eq!(tex(r"\frac{1}{2}"), "1/2");
        assert_eq!(tex(r"\frac{a+b}{c}"), "(a+b)/c");
        assert_eq!(tex(r"\sqrt{2}"), "√2");
        assert_eq!(tex(r"\sqrt{x+1}"), "√(x+1)");
        assert_eq!(tex(r"x^{n+1}"), "xⁿ⁺¹");
        assert_eq!(tex(r"e^{i\pi}"), "e^(iπ)");
        assert_eq!(tex(r"H_0 = 67.4\,\text{km s}^{-1}"), "H₀ = 67.4 km s⁻¹");
        assert_eq!(tex(r"\hat{x}"), "x\u{302}");
        assert_eq!(tex(r"\mathcal{L}"), "L");
        assert_eq!(tex(r"\unknown"), "unknown");
        // Environments read as their cells (VERIFY-CLEAN5 M-2: a screen reader never says "beginpmatrix")
        assert_eq!(tex(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"), " a b ; c d ");
        assert_eq!(tex(r"\begin{array}{ll} 1 & 2 \end{array}"), " 1 2 ");
        assert_eq!(tex(r"\operatorname*{arg\,max}_\theta"), "arg max_θ");
    }

    #[test]
    fn math_comes_out_in_the_forms_the_view_draws_and_prices_do_not() {
        assert_eq!(render("The $\\chi^2$ test.", false), "The $\\chi^2$ test.");
        assert_eq!(render("The \\(\\chi^2\\) test.", false), "The $\\chi^2$ test.");
        assert_eq!(render("It costs $5 and $10.", false), shown("It costs \\$5 and \\$10."));
        assert_eq!(render("Both $ x $ and $5$.", false), shown("Both \\$ x \\$ and $5$."));
        assert_eq!(render("So\n$$E = mc^2$$\nends", false), "So\n\n$$\nE = mc^2\n$$\n\nends");
        assert_eq!(render("So \\[E = mc^2\\] ends", false), "So \n\n$$\nE = mc^2\n$$\n\nends");
        assert_eq!(render("Over\n$$\n\\frac{a}{b}\n$$\nlines", false), "Over\n\n$$\n\\frac{a}{b}\n$$\n\nlines");
        assert_eq!(render("Over\n\\[\n\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}\n\\]\n", false), "Over\n\n$$\n\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}\n$$\n\n");
        assert_eq!(render("`$x$` and\n```\n$y$\n```\n", false), "`$x$` and\n```\n$y$\n```\n");
        assert_eq!(render("escaped \\$x$", false), shown("escaped \\$x\\$"));
        assert_eq!(render("unclosed $x", false), shown("unclosed \\$x"));
        // A display never closed shows as written (VERIFY-CLEAN3 L-2)
        assert_eq!(render("a display never closed\n$$\nx^2", false), "a display never closed\n`$$ x^2`");
        // While the answer streams, a display waits for its end
        assert_eq!(render("so\n$$\nx^2 +", true), "so\n");
        assert_eq!(render("so \\[x^2 +", true), "so ");
        assert_eq!(render("so $$x^2 +", true), "so ");
        assert_eq!(render("so \\(x^2 +", true), "so ");
        // but only on the line still arriving, and a price doesn't wait
        assert_eq!(render("so \\[x^2 +\nmore", true), "so \\[x^2 +\nmore");
        assert_eq!(render("it costs $5", true), shown("it costs \\$5"));
    }

    /// Dollars that aren't a display never take the rest of the answer with them (VERIFY-CLEAN2 M-1)
    #[test]
    fn stray_dollars_never_swallow_the_answer() {
        let md = "One: adjacent $x$$y$ here.\n\nTwo: a cite after it [p. 5](folio://page/5).\n\nThree: a price of $5, and $x$ after it.\n\nFour: an unclosed \\[ bracket and \\( paren in prose.\n\nFive: a lone $$ in prose, then a cite [p. 5](folio://page/5).";
        let want = shown("One: adjacent $x y$ here.\n\nTwo: a cite after it [p. 5](folio://page/5).\n\nThree: a price of \\$5, and $x$ after it.\n\nFour: an unclosed \\[ bracket and \\( paren in prose.\n\nFive: a lone \\$\\$ in prose, then a cite [p. 5](folio://page/5).");
        assert_eq!(render(md, false), want);
        // The same, at every point while it streams: what is shown is always the start of the
        // whole, never more held back than the line still arriving
        for (n, _) in md.char_indices() {
            let part = render(&md[..n], true);
            let done_lines = md[..n].rfind('\n').map_or(0, |e| e + 1);
            let shown = render(&md[..done_lines], true);
            assert!(part.starts_with(&shown), "at {n}: {part:?} lost {shown:?}");
        }
        // A lone $$ at the start of a line, a paragraph before any end: text, and the rest too
        assert_eq!(render("$$\nnot math\n\nTwo [p. 5](folio://page/5).", false), shown("\\$\\$\nnot math\n\nTwo [p. 5](folio://page/5)."));
        assert_eq!(render("$$\nnot math\n\nTwo", true), shown("\\$\\$\nnot math\n\nTwo"));
        // A lone $$ at the very end
        assert_eq!(render("Ends with $$", false), shown("Ends with \\$\\$"));
        assert_eq!(render("Ends with\n$$", false), shown("Ends with\n\\$\\$"));
        // An unclosed \[ at a line's start, then prose: the formula as written, the prose as it was
        assert_eq!(render("\\[ x\n\nprose [p. 2](folio://page/2)", false), "`\\[ x`\n\nprose [p. 2](folio://page/2)");
        // A real display, closed, still works after all that
        assert_eq!(render("$x$$y$\n$$\nE\n$$\n", false), "$x y$\n\n$$\nE\n$$\n\n");
        // Adjacent only: a space between keeps them two
        assert_eq!(render("$x$ $y$", false), "$x$ $y$");
    }

    /// VERIFY-CLEAN3 N-1: a display in a quote is drawn in the quote
    #[test]
    fn a_display_in_a_quote_is_drawn_there() {
        assert_eq!(render("> Einstein:\n> $$\n> E = mc^2\n> $$\nAfter.\n", false), "> Einstein:\n>\n> $$\n> E = mc^2\n> $$\n>\nAfter.\n");
        assert_eq!(render("> As \\(x^2\\) grows\n", false), "> As $x^2$ grows\n");
        // A quote in a quote, and a quote while it streams
        assert_eq!(render(">> $$x$$\n", false), "> > $$\n> > x\n> > $$\n> >\n");
        assert_eq!(render("> $$\n> E = m", true), "");
    }

    /// VERIFY-CLEAN3 N-2: prose after a stray `$$` isn't held back while the answer streams
    #[test]
    fn prose_after_a_stray_opener_shows_as_it_streams() {
        let held = render("Before.\n\n$$ starts this line in prose,\nthen a second line arrives", true);
        assert!(held.contains("then a second line arrives"), "{held}");
        // A display being written still waits for its end
        assert_eq!(render("Before.\n\n$$\nE = m", true), "Before.\n\n");
    }

    /// VERIFY-CLEAN3 L-1..L-3: prose between `$$`s, unclosed displays and escaped brackets
    #[test]
    fn what_isnt_a_formula_stays_as_written() {
        // L-1: "$$ twice $$" in a sentence, and a paragraph that starts with $$ and ends at a price
        assert_eq!(render("Two: $$ twice $$ on one line, then a cite [p. 5].", false), shown("Two: \\$\\$ twice \\$\\$ on one line, then a cite [p. 5]."));
        let md = "$$ starts this line in prose,\nthen a second line with a cite [p. 5],\nand a price of $$10 to close it.";
        assert_eq!(render(md, false), shown("\\$\\$ starts this line in prose,\nthen a second line with a cite [p. 5],\nand a price of \\$\\$10 to close it."));
        // While it streams, prose after a $$ line isn't held back (VERIFY-CLEAN3 N-2)
        assert_eq!(render("$$ starts this line in prose,\nthen more", true), shown("\\$\\$ starts this line in prose,\nthen more"));
        // L-2: never closed, the TeX is kept whole: no emphasis taken from its stars, no
        // escapes eaten
        let md = "$$\nS = \\sum_i a_i b_i + \\frac{x^*}{y^*} \\cdot w_k\n\nNext paragraph [p. 5].";
        assert_eq!(render(md, false), "`$$ S = \\sum_i a_i b_i + \\frac{x^*}{y^*} \\cdot w_k`\n\nNext paragraph [p. 5].");
        // Stopped inside a display, at a line's start or after words
        assert_eq!(render("$$ \\int_0^\\infty e^{-x^2}\\,dx =", false), "`$$ \\int_0^\\infty e^{-x^2}\\,dx =`");
        assert_eq!(render("So $$ \\int_0^\\infty e^{-x^2}\\,dx =", false), "So `$$ \\int_0^\\infty e^{-x^2}\\,dx =`");
        // L-3: an escaped bracket stays one
        assert_eq!(render("\\[1\\] An escaped reference number [p. 5].", false), "\\[1\\] An escaped reference number [p. 5].");
        assert_eq!(render("See \\[2, 3\\].", false), "See \\[2, 3\\].");
        // Real displays are untouched
        assert_eq!(render("$$\\begin{aligned} a &= b \\end{aligned}$$", false), "$$\n\\begin{aligned} a &= b \\end{aligned}\n$$\n\n");
        assert_eq!(render("\\[ \\text{Loss} = -\\sum_i y_i \\log p_i \\]", false), "$$\n\\text{Loss} = -\\sum_i y_i \\log p_i\n$$\n\n");
        assert_eq!(render("$$\nf(x) = \\begin{cases} 1 & \\text{if } x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}\n$$", false), "$$\nf(x) = \\begin{cases} 1 & \\text{if } x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}\n$$\n\n");
        assert_eq!(render("$$y = \\operatorname{softmax}(z)_i = e^{z_i}$$", false), "$$\ny = \\operatorname{softmax}(z)_i = e^{z_i}\n$$\n\n");
    }

    /// Real displays from ML, physics and statistics papers, many with words for variables
    pub const FORMULAS: &str = include_str!("corpus/formulas.tex");
    /// Prose a stray pair of `$$` can hold
    pub const PROSE: &str = include_str!("corpus/prose.txt");

    pub fn formulas() -> impl Iterator<Item = &'static str> {
        FORMULAS.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('%'))
    }

    pub fn prose_lines() -> impl Iterator<Item = &'static str> {
        PROSE.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    }

    #[test]
    fn prose_and_formulas_are_told_apart() {
        for p in prose_lines() {
            assert!(prose(p), "{p:?} is prose");
        }
        for f in ["E = mc^2", "x", "\\int_0^\\infty e^{-x^2}\\,dx", "N_{eff} = 3.04", "x_{train} + y^{test}", "Loss = -\\sum_i y_i", "\\mathrm{softmax}(z)", "\\begin{pmatrix} a & b \\end{pmatrix}", "a b c d", "softmax(z)"] {
            assert!(!prose(f), "{f:?} is a formula");
        }
        let n = formulas().count();
        assert!(n >= 30, "the corpus has {n} formulas");
        for f in formulas() {
            assert!(!prose(f), "{f:?} is a formula");
        }
    }

    /// VERIFY-CLEAN4 M-1: every formula in the corpus is a display in each way models write one,
    /// and the prose stays text
    #[test]
    fn real_formulas_are_displays_whatever_their_words() {
        for f in formulas() {
            let want = format!("$$\n{f}\n$$\n\n");
            for md in [format!("$${f}$$"), format!("$$ {f} $$"), format!("$$\n{f}\n$$"), format!("\\[\n{f}\n\\]"), format!("\\[ {f} \\]")] {
                assert!(render(&md, false).contains(&want), "{md:?} became {:?}", render(&md, false));
            }
            let md = format!("The loss \\[ {f} \\] is minimised.");
            assert!(render(&md, false).contains(&want), "{md:?} became {:?}", render(&md, false));
        }
        for p in prose_lines() {
            for md in [format!("Before $${p}$$ after."), format!("$${p}\nand more.\n$$")] {
                let out = render(&md, false);
                assert!(!out.contains("$$\n"), "{md:?} became {out:?}");
            }
        }
        // The verifier's three, exactly
        let md = "$$ Attention(Q, K, V) = softmax\\left(\\frac{QK^T}{\\sqrt{d_k}}\\right) V $$\n\n$$\nPrecision = \\frac{TP}{TP + FP}, \\quad Recall = \\frac{TP}{TP + FN}\n$$\n\nThe loss \\[ Loss = CrossEntropy(y, \\hat{y}) \\] is minimised.";
        assert_eq!(
            render(md, false),
            "$$\nAttention(Q, K, V) = softmax\\left(\\frac{QK^T}{\\sqrt{d_k}}\\right) V\n$$\n\n\n$$\nPrecision = \\frac{TP}{TP + FP}, \\quad Recall = \\frac{TP}{TP + FN}\n$$\n\n\nThe loss \n\n$$\nLoss = CrossEntropy(y, \\hat{y})\n$$\n\nis minimised."
        );
    }

    /// VERIFY-CLEAN5's own corpus: an answer of 22 displays from papers, inline formulas, italic
    /// products, worded formulas (L-3), and prose and prices that must stay text (N-6)
    pub const VERIFY5: &str = include_str!("corpus/verify5.md");

    #[test]
    fn the_verifiers_corpus_reads_as_written() {
        let out = render(VERIFY5, false);
        assert_eq!(out.matches("$$\n").count(), 2 * 22, "{out}");
        // Each worded formula is one display (L-3)
        for f in ["Net Income = Revenue - Total Expenses", "tokens per second = \\frac{batch \\cdot seq}{time}", "Learning Rate = 3 \\times 10^{-4}"] {
            assert!(out.contains(&format!("$$\n{f}\n$$")), "{f}: {out}");
        }
        // Prose and prices stay text, the two dollars kept together (N-6)
        let last = out.lines().find(|l| l.starts_with("Prose and prices")).unwrap();
        assert_eq!(
            last,
            shown("Prose and prices stay text: a sentence between stray dollars, \\$\\$ like this one, which is not a formula \\$\\$, and prices: \\$5 and \\$10, \\$5M to \\$10M, \\$3.50, \\$4.25 and \\$10, three dollars \\$\\$\\$ alone, and From \\$\\$20 to \\$\\$30.")
        );
        assert_eq!(render("From $$20 to $$30.", false), shown("From \\$\\$20 to \\$\\$30."));
        assert_eq!(render("$$20 to\n$$30 more", false), shown("\\$\\$20 to\n\\$\\$30 more"));
        // A display that starts with a figure is still one
        assert_eq!(render("$$2^n$$", false), "$$\n2^n\n$$\n\n");
        // L-3: "Area = width times height" is still prose; a named quantity isn't
        assert!(prose("Area = width times height"));
        assert!(!prose("Net Income = Revenue - Total Expenses"));
        assert!(!prose("tokens per second = \\frac{batch \\cdot seq}{time}"));
    }

    /// VERIFY-CLEAN4 N-4: the stop after a display is drawn with it, not left on its own line
    #[test]
    fn a_stop_after_a_display_joins_it() {
        assert_eq!(render("The value \\[ x^2 \\].", false), "The value \n\n$$\nx^2.\n$$\n\n");
        assert_eq!(render("So $$x^2$$ , then", false), "So \n\n$$\nx^2\n$$\n\n, then");
        assert_eq!(render("So\n$$\nx^2\n$$.\nNext", false), "So\n\n$$\nx^2.\n$$\n\nNext");
        assert_eq!(render("So $$x^2$$, and more.", false), "So \n\n$$\nx^2\n$$\n\n, and more.");
    }

    #[test]
    fn a_formula_that_cant_be_typeset_shows_as_written() {
        // Stands in for folio-math: anything with "bad" in it can't be read
        let ok = |t: &str, _: bool| !t.contains("bad");
        let r = |md: &str| render_checked(md, false, &ok);
        assert_eq!(r("A $bad{$ one and $x$."), "A `$bad{$` one and $x$.");
        assert_eq!(r("A \\(bad\\) one."), "A `\\(bad\\)` one.");
        // A display that can't be read stays inline, as written, not rewritten into a block
        assert_eq!(r("So $$\\begin{pmatrix} bad$$ ends"), "So `$$\\begin{pmatrix} bad$$` ends");
        assert_eq!(r("Over\n$$\nbad^2\n$$\nlines"), "Over\n`$$ bad^2 $$`\nlines");
        // Backticks inside take a longer fence
        assert_eq!(r("$bad`x$"), "``$bad`x$``");
        assert_eq!(r("$x$ fine"), "$x$ fine");
    }
}
