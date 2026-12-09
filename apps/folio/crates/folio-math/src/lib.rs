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

/// TeX's own operator names, as models write them bare (`max(0, x)`, `log p`): set as the command,
/// so they are upright and spaced as operators, and `\max_i` takes its limits below in a display
const TEX_OPERATORS: &[&str] = &[
    "log", "ln", "exp", "sin", "cos", "tan", "sinh", "cosh", "tanh", "arcsin", "arccos", "arctan", "max", "min", "sup", "inf", "lim",
    "det", "arg",
];
/// Functions papers set as operator names
const FUNCTIONS: &[&str] = &[
    "softmax", "sigmoid", "softplus", "logsumexp", "ReLU", "GELU", "SiLU", "clip", "diag", "erf", "Concat", "MultiHead", "LayerNorm",
    "BatchNorm", "Dropout", "Attention", "CrossEntropy", "FFN", "MLP", "Var", "Cov", "Corr", "KL",
];
/// Names of quantities, and words, that no one writes as a product of variables, whatever their case
const NAMES: &[&str] = &[
    "Loss", "Precision", "Recall", "Accuracy", "IoU", "ELBO", "BIC", "AIC", "MSE", "RMSE", "MAE", "NLL", "AUC", "BLEU", "ROUGE", "PSNR",
    "SSIM", "FID", "SNR", "otherwise", "where",
];

/// `tex` with the words in it set upright, as papers set a named function or quantity
/// (`\mathrm{Attention}(Q, K, V) = \operatorname{softmax}(…)`; VERIFY-CLEAN4 M-1), and nothing
/// else (VERIFY-CLEAN5 M-1). Letters side by side are a product of variables in TeX (`abc`,
/// `pV = nRT`, `PDP^{-1}`, `dxdydz`), so a run of them is set upright only when it is very likely
/// a word:
/// - a name from the lists above: TeX's operators (`max` → `\max`), functions papers name
///   (`softmax`, `ReLU`, `argmax` → `\operatorname*{arg\,max}`) and named quantities (`Loss`,
///   `BIC`, `IoU`);
/// - a capitalised or mixed-case word of four letters or more (`Revenue`, `CrossEntropy`);
/// - words set apart by spaces, which TeX would run together: `Net Income`, `tokens per second`
///   become one `\text{…}`, spaces kept (VERIFY-CLEAN5 L-3).
///
/// Everything else stays italic, as TeX sets it: italic is never wrong in a way a reader of
/// physics notices, a roman product is. Sub- and superscripts are never touched (`\epsilon_{ijk}`,
/// `e^{ikx}`, `R_{abcd}`), and neither is what a command takes as text or a name (`\text{…}`,
/// `\operatorname{…}`, `\begin{array}{lll}`).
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
    let letters = |mut i: usize| -> usize {
        while i < b.len() && b[i].is_ascii_alphabetic() {
            i += 1;
        }
        i
    };
    // Past a command at `i` (its backslash): a named one's text arguments too
    let command = |mut i: usize| -> usize {
        i += 1;
        let name = i;
        i = letters(i);
        if i == name {
            // An escaped character (\{, \, …)
            return i + tex[i..].chars().next().map_or(0, char::len_utf8);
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
        i
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i = command(i),
            // A script, left as it is: a group, a command and its arguments, or one character
            b'^' | b'_' => {
                i += 1;
                while b.get(i) == Some(&b' ') {
                    i += 1;
                }
                match b.get(i) {
                    Some(b'{') => i = skip_group(i),
                    Some(b'\\') => {
                        i = command(i);
                        while b.get(i) == Some(&b'{') {
                            i = skip_group(i);
                        }
                    }
                    Some(_) => i += tex[i..].chars().next().map_or(1, char::len_utf8),
                    None => {}
                }
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                i = letters(i);
                // Words apart by spaces: one phrase
                let mut runs = vec![&tex[start..i]];
                let mut end = i;
                loop {
                    let mut k = end;
                    while b.get(k) == Some(&b' ') {
                        k += 1;
                    }
                    if k == end || !b.get(k).is_some_and(u8::is_ascii_alphabetic) {
                        break;
                    }
                    end = letters(k);
                    runs.push(&tex[k..end]);
                }
                let set = if runs.len() > 1 && phrase(&runs) {
                    i = end;
                    Some(format!("\\text{{{}}}", &tex[start..end]))
                } else {
                    word(&tex[start..i])
                };
                if let Some(set) = set {
                    out.push_str(&tex[copied..start]);
                    out.push_str(&set);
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

/// How a run of letters outside any command is set, if not as italic variables
fn word(w: &str) -> Option<String> {
    if TEX_OPERATORS.contains(&w) {
        Some(format!("\\{w}"))
    } else if let Some(op) = w.strip_prefix("arg").filter(|op| matches!(*op, "max" | "min")) {
        Some(format!("\\operatorname*{{arg\\,{op}}}"))
    } else if FUNCTIONS.contains(&w) {
        Some(format!("\\operatorname{{{w}}}"))
    } else if NAMES.contains(&w) || capitalised(w) {
        Some(format!("\\mathrm{{{w}}}"))
    } else {
        None
    }
}

/// A capitalised or mixed-case word of four letters or more (`Revenue`, `CrossEntropy`): it starts
/// with a capital, each capital starts a part of two small letters or more, and it has a vowel.
/// `PDP`, `nRT`, `KE` and `Abcd` are not
fn capitalised(w: &str) -> bool {
    w.len() >= 4
        && w.starts_with(|c: char| c.is_ascii_uppercase())
        && w.contains(['a', 'e', 'i', 'o', 'u', 'y'])
        && w.split(|c: char| c.is_ascii_uppercase()).skip(1).all(|part| part.len() >= 2)
}

/// Whether runs of letters apart by spaces are words a writer separated (`Net Income`, `tokens
/// per second`), not variables: each of two letters or more with a vowel, one a word of four
/// letters or more. `dx dy`, `a b c` and `ab cd` are not
fn phrase(runs: &[&str]) -> bool {
    let vowel = |w: &str| w.contains(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']);
    runs.iter().all(|w| w.len() >= 2 && vowel(w))
        && runs.iter().any(|w| capitalised(w) || (w.len() >= 4 && w.bytes().all(|c| c.is_ascii_lowercase())))
}

#[cfg(test)]
mod tests {
    use super::{render, upright};

    /// VERIFY-CLEAN4 M-1: words upright, as papers set them; variables and text as they are
    #[test]
    fn words_are_set_upright() {
        let cases = [
            (r"Attention(Q, K, V) = softmax\left(\frac{QK^T}{\sqrt{d_k}}\right) V", r"\operatorname{Attention}(Q, K, V) = \operatorname{softmax}\left(\frac{QK^T}{\sqrt{d_k}}\right) V"),
            (r"Precision = \frac{TP}{TP + FP}", r"\mathrm{Precision} = \frac{TP}{TP + FP}"),
            (r"Loss = CrossEntropy(y, \hat y)", r"\mathrm{Loss} = \operatorname{CrossEntropy}(y, \hat y)"),
            (r"Posterior \propto Likelihood \times Prior", r"\mathrm{Posterior} \propto \mathrm{Likelihood} \times \mathrm{Prior}"),
            (r"ReLU(x) = max(0, x)", r"\operatorname{ReLU}(x) = \max(0, x)"),
            (r"argmax_\theta log p(x)", r"\operatorname*{arg\,max}_\theta \log p(x)"),
            (r"\begin{cases} x & x > 0 \\ 0 & otherwise \end{cases}", r"\begin{cases} x & x > 0 \\ 0 & \mathrm{otherwise} \end{cases}"),
            (r"\text{if } x > 0 \text{ otherwise}", r"\text{if } x > 0 \text{ otherwise}"),
            (r"\operatorname*{arg\,max}_\theta \mathrm{Loss}", r"\operatorname*{arg\,max}_\theta \mathrm{Loss}"),
            (r"\begin{array}{lll} a & b & c \end{array}", r"\begin{array}{lll} a & b & c \end{array}"),
            (r"\textcolor{red}{word} + Word", r"\textcolor{red}{word} + \mathrm{Word}"),
            // VERIFY-CLEAN5 L-3: words apart by spaces are one phrase, its spaces kept
            (r"Net Income = Revenue - Total Expenses", r"\text{Net Income} = \mathrm{Revenue} - \text{Total Expenses}"),
            (r"Learning Rate = 3 \times 10^{-4}", r"\text{Learning Rate} = 3 \times 10^{-4}"),
            (r"tokens per second = \frac{batch \cdot seq}{time}", r"\text{tokens per second} = \frac{batch \cdot seq}{time}"),
        ];
        for (tex, want) in cases {
            assert_eq!(upright(tex), want, "{tex}");
        }
        // It draws as the paper's own form does
        let a = render(r"Attention(Q, K, V) = softmax(z)", true).unwrap();
        let b = render(r"\operatorname{Attention}(Q, K, V) = \operatorname{softmax}(z)", true).unwrap();
        assert_eq!(a, b);
    }

    /// VERIFY-CLEAN5 M-1: products of variables and indices stay italic, as TeX sets them. The
    /// verifier's fifteen, then more of the same kind
    #[test]
    fn variables_stay_italic() {
        for tex in [
            r"abc",
            r"xyz",
            r"ijk",
            r"\alpha\beta\gamma",
            r"pV = nRT",
            r"e^{ikx}",
            r"\epsilon_{ijk}",
            r"A = PDP^{-1}",
            r"\psi(x) = A e^{ikx} + B e^{-ikx}",
            r"(\mathbf{a}\times\mathbf{b})_i = \epsilon_{ijk} a_j b_k",
            r"R_{abcd} = -R_{bacd}, \quad \sigma_{ij} = C_{ijkl}\varepsilon_{kl}",
            r"A = PDP^{-1} = LDL^\top, \quad V = abc, \quad dV = dxdydz",
            r"\sum_{ijk} T_{ijk} u_i v_j w_k = \det(ABC)",
            r"KE = \frac{1}{2} m v^2",
            r"SE = \frac{s}{\sqrt{n}}",
            // More: index lists, products, scripts that read as words, short runs
            r"T^{\mu\nu} = g^{\mu\alpha} g^{\nu\beta} T_{\alpha\beta}",
            r"\Gamma^a_{bc} = \frac{1}{2} g^{ad} (\partial_b g_{dc} + \partial_c g_{bd} - \partial_d g_{bc})",
            r"F_{\mu\nu} = \partial_\mu A_\nu - \partial_\nu A_\mu",
            r"d_{model}, \; x_{max}, \; T_{eff}, \; L^{CLIP}, \; p_{data}",
            r"\int f \, dxdy",
            r"QK^T, \; TP + FP, \; dx\,dy",
            r"x^{abc} + y_{abcd}",
            r"e^ikx",
            r"Abcd + ABCD + aBcD",
            r"head_i = W_i x",
            r"dx dy dz",
            r"a b c d",
            r"ab cd",
            r"E = mc^2, \; dx\,dy, \; \alpha\beta",
            r"σ₈ + abc",
        ] {
            assert_eq!(upright(tex), tex, "{tex}");
        }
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
