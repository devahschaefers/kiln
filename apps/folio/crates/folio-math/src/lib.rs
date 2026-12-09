//! TeX math as a vector picture, for the formulas in Ask's answers.
//!
//! RaTeX (a Rust port of KaTeX) parses a formula and lays it out with KaTeX's metrics; its SVG
//! writer turns every glyph into an outline from the bundled KaTeX fonts, so the picture needs
//! no fonts to draw and stays sharp at any size. All paint is black: Folio draws the picture as
//! a mask in the surrounding text's colour, so a formula matches its sentence in every look.
//!
//! Rendering is pure and quick (well under a millisecond for a typical formula), but answers
//! can hold many, so Folio renders them off the main thread and keeps each one.

use ratex_layout::{layout, to_display_list, validate_layout, LayoutOptions};
use ratex_svg::{render_to_svg, SvgOptions};
use ratex_types::math_style::MathStyle;
use std::borrow::Cow;

/// SVG user units per em
const EM: f64 = 64.0;
/// Longer than any formula an answer needs; past it, the source shows instead
const MAX_LEN: usize = 4000;

/// A formula drawn: an SVG whose box is `width` × (`height` + `depth`) em, with the baseline
/// `height` em from the top
#[derive(Clone, Debug, PartialEq)]
pub struct Formula {
    pub svg: String,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

/// Whether `tex` can be typeset: it parses and lays out (no picture is made, so this is cheap
/// enough to ask of every formula as an answer streams). One that can't shows as its source.
pub fn readable(tex: &str, display: bool) -> bool {
    let tex = upright(tex.trim());
    let tex = tex.as_ref();
    if tex.is_empty() || tex.len() > MAX_LEN {
        return false;
    }
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    std::panic::catch_unwind(|| -> Result<(), String> {
        let ast = ratex_parser::parse(tex).map_err(|e| e.to_string())?;
        let lbox = layout(&ast, &LayoutOptions::default().with_style(style));
        validate_layout(&lbox)
    })
    .is_ok_and(|r| r.is_ok())
}

/// `tex` (without its `$` delimiters) laid out as inline math (`display` false: text style,
/// as in a sentence) or a display (centred on its own line, large operators and fractions full
/// size). An error says why it couldn't be read; the caller then shows the source.
pub fn render(tex: &str, display: bool) -> Result<Formula, String> {
    let tex = upright(tex.trim());
    let tex = tex.as_ref();
    if tex.is_empty() {
        return Err("an empty formula".into());
    }
    if tex.len() > MAX_LEN {
        return Err("a formula too long to draw".into());
    }
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    // The model writes these formulas; a bug in the layout must not take Folio down with it
    let laid = std::panic::catch_unwind(|| -> Result<_, String> {
        let ast = ratex_parser::parse(tex).map_err(|e| e.to_string())?;
        let lbox = layout(&ast, &LayoutOptions::default().with_style(style));
        validate_layout(&lbox)?;
        Ok(to_display_list(&lbox))
    })
    .map_err(|_| "a formula the layout couldn't handle".to_string())??;
    if !(laid.width > 0. && laid.height + laid.depth > 0.) || !laid.width.is_finite() {
        return Err("a formula with nothing to draw".into());
    }
    let svg = render_to_svg(
        &laid,
        &SvgOptions { font_size: EM, padding: 0., stroke_width: 2.4, embed_glyphs: true, font_dir: String::new() },
    );
    Ok(Formula { svg, width: laid.width as f32, height: laid.height as f32, depth: laid.depth.max(0.) as f32 })
}

/// `tex` with its words set upright, as papers set a named function or quantity
/// (`\mathrm{Attention}(Q, K, V) = \mathrm{softmax}(…)`, `d_{\mathrm{model}}`): a run of three
/// letters or more outside any command, which TeX would set as a product of italic letters
/// (VERIFY-CLEAN4 M-1: models write `softmax(z)`, `Precision = …`). Shorter runs stay
/// variables (`QK`, `TP`, `dx`); what a command takes as text or a name (`\text{…}`,
/// `\operatorname{…}`, `\begin{array}{lll}`) is left as it is.
pub fn upright(tex: &str) -> Cow<'_, str> {
    // Commands whose braced argument is text or a name, not mathematics
    const NAMED: &[&str] = &[
        "text", "textrm", "textit", "textbf", "textsf", "texttt", "textnormal", "mathrm", "mathit", "mathbf", "mathsf", "mathtt", "mathcal", "mathbb",
        "mathfrak", "mathscr", "mathnormal", "boldsymbol", "operatorname", "begin", "end", "mbox", "hbox", "color", "textcolor", "label", "tag", "hspace",
        "vspace", "href", "url", "unit", "mathop",
    ];
    let b = tex.as_bytes();
    let skip_group = |mut i: usize| -> usize {
        let mut depth = 0;
        while i < b.len() {
            match b[i] {
                b'\\' => i += 1,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        b.len()
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 1;
                let name = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                if i == name {
                    // An escaped character (\{, \, …): past it
                    i += 1;
                    continue;
                }
                if NAMED.contains(&&tex[name..i]) {
                    if b.get(i) == Some(&b'*') {
                        i += 1;
                    }
                    // Its argument (two for \textcolor and \href; an environment's spec too)
                    let groups = match &tex[name..i] {
                        "textcolor" | "href" => 2,
                        "begin" => usize::MAX,
                        _ => 1,
                    };
                    let mut n = 0;
                    while n < groups && b.get(i) == Some(&b'{') {
                        i = skip_group(i);
                        n += 1;
                    }
                }
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                if i - start >= 3 {
                    out.push_str(&tex[copied..start]);
                    out.push_str("\\mathrm{");
                    out.push_str(&tex[start..i]);
                    out.push('}');
                    copied = i;
                }
            }
            _ => i += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(tex);
    }
    out.push_str(&tex[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::{render, upright};

    /// VERIFY-CLEAN4 M-1: words upright, as papers set them; variables and text as they are
    #[test]
    fn words_are_set_upright() {
        let cases = [
            (r"Attention(Q, K, V) = softmax\left(\frac{QK^T}{\sqrt{d_k}}\right) V", r"\mathrm{Attention}(Q, K, V) = \mathrm{softmax}\left(\frac{QK^T}{\sqrt{d_k}}\right) V"),
            (r"Precision = \frac{TP}{TP + FP}", r"\mathrm{Precision} = \frac{TP}{TP + FP}"),
            (r"PE_{(pos, 2i)} = \sin(pos / 10000^{2i/d_{model}})", r"PE_{(\mathrm{pos}, 2i)} = \sin(\mathrm{pos} / 10000^{2i/d_{\mathrm{model}}})"),
            (r"\text{if } x > 0 \text{ otherwise}", r"\text{if } x > 0 \text{ otherwise}"),
            (r"\operatorname*{arg\,max}_\theta \mathrm{Loss}", r"\operatorname*{arg\,max}_\theta \mathrm{Loss}"),
            (r"\begin{array}{lll} a & b & c \end{array}", r"\begin{array}{lll} a & b & c \end{array}"),
            (r"\textcolor{red}{word} + abc", r"\textcolor{red}{word} + \mathrm{abc}"),
            (r"E = mc^2, \; dx\,dy, \; \alpha\beta", r"E = mc^2, \; dx\,dy, \; \alpha\beta"),
            (r"σ₈ + abc", r"σ₈ + \mathrm{abc}"),
        ];
        for (tex, want) in cases {
            assert_eq!(upright(tex), want, "{tex}");
        }
        // It draws as the paper's own form does
        let a = render(r"Attention(Q, K, V) = softmax(z)", true).unwrap();
        let b = render(r"\mathrm{Attention}(Q, K, V) = \mathrm{softmax}(z)", true).unwrap();
        assert_eq!(a, b);
    }

    /// Formulas a model writes about papers like the corpus's, from plain to awkward
    pub const CORPUS: &[(&str, bool)] = &[
        (r"x^2 + y^2 = z^2", false),
        (r"\frac{a}{b}", false),
        (r"\frac{\partial \mathcal{L}}{\partial \theta_i}", true),
        (r"\sum_{i=1}^{n} x_i^2", true),
        (r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}", true),
        (r"\alpha, \beta, \Gamma, \Delta, \sigma_8, \Omega_m h^2", false),
        (r"\chi^2 = \sum_{\ell} \frac{(C_\ell - \hat{C}_\ell)^2}{\sigma_\ell^2}", true),
        (r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}", true),
        (r"\begin{bmatrix} 1 & 0 & 0 \\ 0 & \cos\theta & -\sin\theta \\ 0 & \sin\theta & \cos\theta \end{bmatrix}", true),
        (r"\begin{aligned} f(x) &= (x+1)^2 \\ &= x^2 + 2x + 1 \end{aligned}", true),
        (r"f(x) = \begin{cases} 0 & x < 0 \\ 1 & x \ge 0 \end{cases}", true),
        (r"\left( \frac{1}{2} \right)^{n}", false),
        (r"\lim_{n \to \infty} \left(1 + \frac{1}{n}\right)^n = e", true),
        (r"\hat{H}\psi = E\psi", false),
        (r"\nabla \cdot \mathbf{E} = \frac{\rho}{\varepsilon_0}", false),
        (r"P(A \mid B) = \frac{P(B \mid A)\,P(A)}{P(B)}", true),
        (r"\sqrt[3]{x^3 + y^3}", false),
        (r"\langle \psi | \hat{O} | \psi \rangle", false),
        (r"\mathbb{R}^n \to \mathbb{C}", false),
        (r"\operatorname{tr}(A) = \sum_i A_{ii}", false),
        (r"\overline{z} \cdot \underline{w}, \; \vec{v}, \; \dot{x}, \; \tilde{n}", false),
        (r"a \leq b \neq c \approx d \pm e \times f \div g", false),
        (r"\text{if } x > 0 \text{ then } \log x", false),
        (r"30 \leq \ell \leq 2508", false),
        (r"100 \times 100\ (\ell = 30\text{--}1197)", false),
    ];

    #[test]
    fn every_formula_in_the_corpus_draws_as_outlines() {
        for (tex, display) in CORPUS {
            let f = render(tex, *display).unwrap_or_else(|e| panic!("{tex}: {e}"));
            assert!(f.svg.starts_with("<svg") || f.svg.contains("<svg"), "{tex}");
            assert!(f.svg.contains("<path"), "{tex}: no outlines");
            assert!(!f.svg.contains("<text"), "{tex}: glyphs left as text");
            assert!(f.width > 0.2 && f.width < 40., "{tex}: width {}", f.width);
            assert!(f.height > 0. && f.height + f.depth < 12., "{tex}: {} + {}", f.height, f.depth);
        }
    }

    #[test]
    fn displays_are_larger_than_inline_and_fractions_stack() {
        let inline = render(r"\sum_{i=1}^n \frac{a}{b}", false).unwrap();
        let display = render(r"\sum_{i=1}^n \frac{a}{b}", true).unwrap();
        assert!(display.height + display.depth > inline.height + inline.depth);
        let plain = render("ab", false).unwrap();
        let frac = render(r"\frac{a}{b}", false).unwrap();
        assert!(frac.height > plain.height && frac.depth > plain.depth);
        // A lone symbol has no depth: its baseline is its box's bottom (B-1: the view must
        // still take it as a picture)
        for t in ["x", r"\sigma", r"\alpha", "x^2"] {
            let f = render(t, false).unwrap();
            assert!(f.depth.abs() < 1e-3 && f.height > 0.3, "{t}: {} + {}", f.height, f.depth);
        }
        // A matrix of three rows stands taller than one line of text
        let m = render(r"\begin{pmatrix} 1 \\ 2 \\ 3 \end{pmatrix}", true).unwrap();
        assert!(m.height + m.depth > 3. * (plain.height + plain.depth));
    }

    #[test]
    fn what_cant_be_read_says_so() {
        for bad in [r"\frac{a}{", r"\begin{pmatrix} a", "", "   ", r"\undefinedcommandxyz{1}"] {
            assert!(render(bad, false).is_err(), "{bad:?} drew");
            assert!(!super::readable(bad, false), "{bad:?} called readable");
        }
        for (tex, display) in CORPUS {
            assert!(super::readable(tex, *display), "{tex} not called readable");
        }
        assert!(render(&"x+".repeat(3000), false).is_err());
    }

    #[test]
    fn the_paint_is_black_so_folio_can_tint_it() {
        let f = render(r"\frac{\alpha}{\sqrt{2}}", true).unwrap();
        for c in ["rgba(", "rgb(", "fill=\"#"] {
            for (i, _) in f.svg.match_indices(c) {
                let v = &f.svg[i..(i + 24).min(f.svg.len())];
                assert!(v.contains("0,0,0") || v.contains("#000"), "paint {v}");
            }
        }
    }

    /// FOLIO_MATH_OUT=<dir>: write the corpus as SVG files, to look at
    #[test]
    fn corpus_files() {
        let Some(dir) = std::env::var_os("FOLIO_MATH_OUT") else { return };
        std::fs::create_dir_all(&dir).unwrap();
        for (i, (tex, display)) in CORPUS.iter().enumerate() {
            let f = render(tex, *display).unwrap();
            std::fs::write(std::path::Path::new(&dir).join(format!("{i:02}.svg")), f.svg).unwrap();
        }
    }
}
