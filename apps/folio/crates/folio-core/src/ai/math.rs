//! Mathematics in answers. The Markdown view shows TeX source as it is, so `$…$` and `$$…$$`
//! are turned into plain Unicode first: Greek letters and common symbols by name, `^2` and `_i`
//! as superscripts and subscripts where Unicode has them, `\frac{a}{b}` as a/b, `\sqrt{x}` as
//! √x. Inline math becomes italic text; a display becomes its own paragraph. Prices ("$5 and
//! $10"), code and links are left alone (an opening `$` must touch its formula, the closing one
//! must not be followed by a digit, as in Pandoc).

/// `md` with its math turned to Unicode
pub fn render(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut fence: Option<&str> = None;
    let mut display: Option<String> = None;
    for line in md.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(f) = fence {
            out.push_str(line);
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if let Some(d) = display.as_mut() {
            // Inside a display spanning lines
            match line.find("$$") {
                Some(e) => {
                    d.push_str(&line[..e]);
                    out.push_str(&format!("\n*{}*\n", tex(d.trim())));
                    display = None;
                    inline_line(&line[e + 2..], &mut out);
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
        if let Some(s) = line.find("$$").filter(|&s| !line[s + 2..].contains("$$") && !in_code(line, s)) {
            inline_line(&line[..s], &mut out);
            display = Some(line[s + 2..].to_string());
            continue;
        }
        inline_line(line, &mut out);
    }
    if let Some(d) = display {
        out.push_str("$$");
        out.push_str(&d);
    }
    out
}

/// Whether byte `at` of `line` is inside an inline code span
fn in_code(line: &str, at: usize) -> bool {
    line[..at].matches('`').count() % 2 == 1
}

fn inline_line(line: &str, out: &mut String) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut code = false;
    while i < line.len() {
        let c = b[i];
        if c == b'`' {
            code = !code;
        } else if c == b'\\' && b.get(i + 1) == Some(&b'$') {
            out.push_str("\\$");
            i += 2;
            continue;
        } else if !code && c == b'$' {
            let display = b.get(i + 1) == Some(&b'$');
            let open = if display { 2 } else { 1 };
            let rest = &line[i + open..];
            let close = if display { rest.find("$$") } else { find_inline_close(rest) };
            if let Some(e) = close {
                let body = &rest[..e];
                let ok = !body.is_empty() && (display || (!body.starts_with(' ') && !body.ends_with(' ')));
                if ok {
                    let u = tex(body.trim());
                    if display {
                        out.push_str(&format!("\n\n*{u}*\n\n"));
                    } else {
                        out.push_str(&format!("*{u}*"));
                    }
                    i += open + e + open;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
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
    fn inline_and_display_math_render_and_prices_do_not() {
        assert_eq!(render("The $\\chi^2$ test."), "The *χ²* test.");
        assert_eq!(render("It costs $5 and $10."), "It costs $5 and $10.");
        assert_eq!(render("Both $ x $ and $5$."), "Both $ x $ and *5*.");
        assert_eq!(render("So\n$$E = mc^2$$\nends"), "So\n\n\n*E = mc²*\n\n\nends");
        assert_eq!(render("Over\n$$\n\\frac{a}{b}\n$$\nlines"), "Over\n\n*a/b*\n\nlines");
        assert_eq!(render("`$x$` and\n```\n$y$\n```\n"), "`$x$` and\n```\n$y$\n```\n");
        assert_eq!(render("escaped \\$x$"), "escaped \\$x$");
        assert_eq!(render("unclosed $x"), "unclosed $x");
    }
}
