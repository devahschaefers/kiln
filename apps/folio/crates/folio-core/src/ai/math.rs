//! Mathematics in answers, made ready for the Markdown view. Models write TeX four ways:
//! `$…$` and `\(…\)` inline, `$$…$$` and `\[…\]` displayed. The view's Markdown parser knows
//! `$…$` inline and a `$$` block on lines of its own, and draws both as typeset formulas
//! (folio-math), so the other forms are rewritten into those. A `$` that isn't math (prices:
//! "$5 and $10") is escaped, since the parser would otherwise take it for a formula: an opening
//! `$` must touch its formula and the closing one must not be followed by a digit, as in Pandoc.
//! Code spans and fences are left alone. A formula that can't be typeset (`readable` says so)
//! shows as its source, exactly as the model wrote it, in a code span that wraps with the line.
//! [`tex`] gives a formula's plain-text reading (for copying and screen readers).

/// Whether a formula (its TeX, and whether it's a display) can be typeset
pub type Readable<'a> = &'a dyn Fn(&str, bool) -> bool;

/// `md` with its math in the forms the Markdown view draws. `streaming`: `md` is an answer still
/// arriving, so a display not yet closed is left out until it is (drawn half written, it would
/// only fail)
pub fn render(md: &str, streaming: bool) -> String {
    render_checked(md, streaming, &|_, _| true)
}

/// [`render`], with the formulas `readable` refuses shown as their source
pub fn render_checked(md: &str, streaming: bool, readable: Readable<'_>) -> String {
    let mut out = String::with_capacity(md.len() + 16);
    let mut fence: Option<&str> = None;
    // Inside a display spanning lines: its text so far, and the closing delimiter
    let mut display: Option<(String, &str, &str)> = None;
    for line in md.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(f) = fence {
            out.push_str(line);
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if let Some((d, open, close)) = display.as_mut() {
            match line.find(*close) {
                Some(e) => {
                    d.push_str(&line[..e]);
                    let rest = &line[e + close.len()..];
                    if readable(d.trim(), true) {
                        block(d, &mut out);
                        inline_line(&rest[after_block(rest.as_bytes(), 0)..], &mut out, readable);
                    } else {
                        source(&format!("{open}{d}{close}"), &mut out);
                        inline_line(rest, &mut out, readable);
                    }
                    display = None;
                }
                None => d.push_str(line),
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            out.push_str(line);
            continue;
        }
        // A display opening on this line and closing on a later one
        let opens = [("$$", "$$"), ("\\[", "\\]")]
            .into_iter()
            .find_map(|(o, c)| line.find(o).filter(|&s| !line[s + 2..].contains(c) && !in_code(line, s)).map(|s| (s, o, c)));
        if let Some((s, open, close)) = opens {
            inline_line(&line[..s], &mut out, readable);
            display = Some((line[s + 2..].to_string(), open, close));
            continue;
        }
        inline_line(line, &mut out, readable);
    }
    if let Some((d, open, _)) = display {
        if !streaming {
            if readable(d.trim(), true) {
                block(&d, &mut out);
            } else {
                source(&format!("{open}{d}"), &mut out);
            }
        }
    }
    out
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

/// Whether byte `at` of `line` is inside an inline code span
fn in_code(line: &str, at: usize) -> bool {
    line[..at].matches('`').count() % 2 == 1
}

fn inline_line(line: &str, out: &mut String, readable: Readable<'_>) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut code = false;
    while i < line.len() {
        let c = b[i];
        if c == b'`' {
            code = !code;
        } else if !code && c == b'\\' && b.get(i + 1) == Some(&b'$') {
            out.push_str("\\$");
            i += 2;
            continue;
        } else if !code && c == b'\\' && matches!(b.get(i + 1), Some(b'(') | Some(b'[')) {
            let (close, display) = if b[i + 1] == b'(' { ("\\)", false) } else { ("\\]", true) };
            if let Some(e) = line[i + 2..].find(close) {
                let body = line[i + 2..i + 2 + e].trim();
                if !body.is_empty() {
                    if !readable(body, display) {
                        source(&line[i..i + 2 + e + 2], out);
                        i += 2 + e + 2;
                        continue;
                    }
                    if display {
                        block(body, out);
                    } else {
                        inline(body, out);
                    }
                    i += 2 + e + 2;
                    if display {
                        i = after_block(b, i);
                    }
                    continue;
                }
            }
        } else if !code && c == b'$' {
            let display = b.get(i + 1) == Some(&b'$');
            let open = if display { 2 } else { 1 };
            let rest = &line[i + open..];
            let close = if display { rest.find("$$") } else { find_inline_close(rest) };
            if let Some(e) = close {
                let body = &rest[..e];
                let ok = !body.trim().is_empty() && (display || (!body.starts_with(' ') && !body.ends_with(' ')));
                if ok && !readable(body.trim(), display) {
                    source(&line[i..i + open + e + open], out);
                    i += open + e + open;
                    continue;
                }
                if ok {
                    if display {
                        block(body, out);
                    } else {
                        inline(body, out);
                    }
                    i += open + e + open;
                    if display {
                        i = after_block(b, i);
                    }
                    continue;
                }
            }
            // Not math: a price, or a lone dollar
            out.push_str(if display { "\\$\\$" } else { "\\$" });
            i += open;
            continue;
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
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
                    "text" | "mathrm" | "mathbf" | "mathit" | "mathcal" | "mathbb" | "operatorname" | "boldsymbol" | "textrm" | "mbox" => {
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
            _ => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn math_comes_out_in_the_forms_the_view_draws_and_prices_do_not() {
        assert_eq!(render("The $\\chi^2$ test.", false), "The $\\chi^2$ test.");
        assert_eq!(render("The \\(\\chi^2\\) test.", false), "The $\\chi^2$ test.");
        assert_eq!(render("It costs $5 and $10.", false), "It costs \\$5 and \\$10.");
        assert_eq!(render("Both $ x $ and $5$.", false), "Both \\$ x \\$ and $5$.");
        assert_eq!(render("So\n$$E = mc^2$$\nends", false), "So\n\n$$\nE = mc^2\n$$\n\nends");
        assert_eq!(render("So \\[E = mc^2\\] ends", false), "So \n\n$$\nE = mc^2\n$$\n\nends");
        assert_eq!(render("Over\n$$\n\\frac{a}{b}\n$$\nlines", false), "Over\n\n$$\n\\frac{a}{b}\n$$\n\nlines");
        assert_eq!(render("Over\n\\[\n\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}\n\\]\n", false), "Over\n\n$$\n\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}\n$$\n\n");
        assert_eq!(render("`$x$` and\n```\n$y$\n```\n", false), "`$x$` and\n```\n$y$\n```\n");
        assert_eq!(render("escaped \\$x$", false), "escaped \\$x\\$");
        assert_eq!(render("unclosed $x", false), "unclosed \\$x");
        assert_eq!(render("a display never closed\n$$\nx^2", false), "a display never closed\n\n$$\nx^2\n$$\n\n");
        // While the answer streams, a display waits for its end
        assert_eq!(render("so\n$$\nx^2 +", true), "so\n");
        assert_eq!(render("so \\[x^2 +", true), "so ");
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
        assert_eq!(r("Over\n$$\nbad\n$$\nlines"), "Over\n`$$ bad $$`\nlines");
        // Backticks inside take a longer fence
        assert_eq!(r("$bad`x$"), "``$bad`x$``");
        assert_eq!(r("$x$ fine"), "$x$ fine");
    }
}
