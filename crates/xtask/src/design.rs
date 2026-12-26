//! Check the decisions a syntax tree can see. A native frame sequence
//! still has to demonstrate that the intended feedback actually plays.
use crate::collect;
use anyhow::{Context, Result, ensure};
use markdown::{ParseOptions, mdast::Node};
use proc_macro2::Span;
use std::{collections::BTreeSet, fs, path::Path};
use syn::{
    Block, Expr, Lit, Stmt,
    visit::{self, Visit},
};

pub fn check() -> Result<()> {
    let mut errors = Vec::new();
    let source = Path::new("crates/shotori-nsh/src");
    let mut files = BTreeSet::new();
    collect(source, source, "rs", &mut files)?;
    for file in files {
        if file == "capsule.rs" || file.starts_with("capsule/") {
            continue;
        }
        let path = source.join(file);
        let tree = syn::parse_file(&fs::read_to_string(&path)?)
            .with_context(|| format!("parsing {}", path.display()))?;
        Motion {
            path: &path,
            errors: &mut errors,
        }
        .visit_file(&tree);
    }

    let root = fs::canonicalize(".")?;
    let mut pages = BTreeSet::from([
        "DESIGN.md".to_owned(),
        ".agents/skills/shotori-capsule/SKILL.md".to_owned(),
    ]);
    collect(Path::new(""), Path::new("docs/design"), "md", &mut pages)?;
    for page in pages {
        let path = Path::new(&page);
        if !path.is_file() {
            errors.push(format!("Missing design entry point {page}"));
            continue;
        }
        let tree = markdown::to_mdast(&fs::read_to_string(path)?, &ParseOptions::gfm())
            .map_err(|e| anyhow::anyhow!("{page}: {e}"))?;
        links(&tree, path, &root, &mut errors);
    }
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

fn links(node: &Node, path: &Path, root: &Path, errors: &mut Vec<String>) {
    let target = match node {
        Node::Link(link) => Some(&link.url),
        Node::Image(image) => Some(&image.url),
        Node::Definition(def) => Some(&def.url),
        _ => None,
    };
    if let Some(url) = target
        && let Some(file) = url.split(['?', '#']).next()
        && !file.is_empty()
        && !file.starts_with("//")
        && !file.contains(':')
    {
        let decoded = percent_encoding::percent_decode_str(file).decode_utf8_lossy();
        let target = match decoded.strip_prefix('/') {
            Some(relative) => root.join(relative),
            None => path.with_file_name(decoded.as_ref()),
        };
        if !target.canonicalize().is_ok_and(|p| p.starts_with(root)) {
            let line = node.position().map_or(1, |p| p.start.line);
            errors.push(format!(
                "{}:{line}: broken local reference to {url}",
                path.display()
            ));
        }
    }
    for child in node.children().into_iter().flatten() {
        links(child, path, root, errors);
    }
}

// A branch may use a numeric threshold in its condition or a zero-duration
// fallback for direct manipulation. Only the returned time belongs to Capsule.
fn literal_duration(expr: &Expr) -> bool {
    let tail = |block: &Block| matches!(block.stmts.last(), Some(Stmt::Expr(expr, None)) if literal_duration(expr));
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Float(n) => n.base10_parse::<f64>().ok() != Some(0.),
            Lit::Int(n) => n.base10_digits() != "0",
            _ => false,
        },
        Expr::Cast(cast) => literal_duration(&cast.expr),
        Expr::Paren(paren) => literal_duration(&paren.expr),
        Expr::Unary(unary) => literal_duration(&unary.expr),
        Expr::Closure(c) => literal_duration(&c.body),
        Expr::Block(b) => tail(&b.block),
        Expr::If(i) => {
            tail(&i.then_branch)
                || i.else_branch
                    .as_ref()
                    .is_some_and(|(_, e)| literal_duration(e))
        }
        Expr::Match(m) => m.arms.iter().any(|arm| literal_duration(&arm.body)),
        _ => false,
    }
}

struct Motion<'a> {
    path: &'a Path,
    errors: &'a mut Vec<String>,
}

impl Motion<'_> {
    fn report(&mut self, span: Span, rule: &str) {
        self.errors.push(format!(
            "{}:{}: {rule} (docs/design/checks.md)",
            self.path.display(),
            span.start().line
        ));
    }
}

impl<'ast> Visit<'ast> for Motion<'_> {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = &call.method;
        // NSH tooltips can be mapped above their owner. An out-of-crop
        // control can then paint text straight into a video or a sheet.
        if name == "tooltip"
            && ["canvas/live.rs", "canvas/record.rs", "canvas/scroll.rs"]
                .iter()
                .any(|file| self.path.ends_with(file))
        {
            self.report(name.span(), "keep live capture hints inside the panel");
        }
        if name == "ease_bezier" {
            self.report(name.span(), "define custom easing in capsule.rs");
        }
        let duration = match name.to_string().as_str() {
            "duration" => call.args.first(),
            "timing" => call.args.get(1),
            _ => None,
        };
        if duration.is_some_and(literal_duration) {
            self.report(name.span(), "use a named Capsule duration");
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(func) = &*call.func {
            let mut path = func.path.segments.iter().rev().map(|s| &s.ident);
            if let Some(name) = path.next() {
                if name == "reduce_motion" && call.args.is_empty() {
                    self.report(name.span(), "read the motion preference through Capsule");
                }
                if let Some(owner) = path.next() {
                    if name == "new"
                        && (owner == "KeyframeTiming" || owner == "Timing")
                        && call.args.first().is_some_and(literal_duration)
                    {
                        self.report(owner.span(), "use a named Capsule duration");
                    }
                    if owner == "Easing" && name == "Bezier" {
                        self.report(owner.span(), "define custom easing in capsule.rs");
                    }
                }
            }
        }
        visit::visit_expr_call(self, call);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(source: &str) -> Vec<String> {
        diagnostics_at("page.rs", source)
    }

    fn diagnostics_at(path: &str, source: &str) -> Vec<String> {
        let mut errors = Vec::new();
        Motion {
            path: Path::new(path),
            errors: &mut errors,
        }
        .visit_file(&syn::parse_file(source).unwrap());
        errors
    }

    #[test]
    fn live_capture_blocks_external_tooltips_without_affecting_the_editor() {
        let source = "fn panel() { button.tooltip(capsule::hint(label)); }";
        for file in ["live", "record", "scroll"] {
            let errors = diagnostics_at(&format!("src/canvas/{file}.rs"), source);
            assert_eq!(errors.len(), 1);
            assert!(errors[0].contains("inside the panel"));
        }
        assert!(diagnostics_at("src/bar/render.rs", source).is_empty());
    }

    #[test]
    fn rejects_local_motion_even_in_reactive_expressions() {
        let findings = diagnostics(
            r#"
            fn page() {
                field.duration(120_f32);
                list.duration(move || { if on.get() { 175. } else { 0. } });
                let a = ui::KeyframeTiming::new(match role { Menu => 85.5, _ => DEFAULT });
                animation.timing(1., (110_u32 as f32), Easing::EaseOut);
                let t = Timing::new(150., Easing::Linear);
                item.ease_bezier(0.2, 0.8, 0.3, 1.35);
                let e = ui::Easing::Bezier(0.2, 0.8, 0.3, 1.);
                if !nsh_core::prelude::reduce_motion() { draw(); }
            }
        "#,
        );
        assert_eq!(findings.len(), 8);
        for (line, finding) in (3..=10).zip(findings) {
            assert!(
                finding.starts_with(&format!("page.rs:{line}:")),
                "{finding}"
            );
        }
    }

    #[test]
    fn permits_tokens_instant_fallbacks_and_unrelated_numbers() {
        let findings = diagnostics(
            r#"
            fn page() {
                // Replacing .duration(140.) and reduce_motion() here.
                let label = "KeyframeTiming::new(72.)";
                let policy = settings.capture.reduce_motion;
                let t = KeyframeTiming::new(capsule::ENTER_MS);
                field.duration(crate::capsule::HOVER_MS);
                list.duration(move || if speed > 1.5 { capsule::SLIDE_MS } else { 0_f32 });
                animation.timing(0.75, capsule::RESPONSE_MS, Easing::EaseOut);
                let elapsed = clip.duration();
            }
        "#,
        );
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn checks_local_links_images_and_definitions_but_ignores_examples() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .canonicalize()
            .unwrap();
        let tree = markdown::to_mdast(
            r#"
[local](../src%2Fmain.rs?view=1#heading) [top](/Cargo.toml) [section](#heading)
[remote](https://example.com) ![remote](//example.com/icon.png)
`[example](absent.md)`
[missing](bad.md) ![missing](bad.png) [defined][id]

[id]: bad.svg

~~~md
[example](absent.md)
~~~
"#,
            &ParseOptions::gfm(),
        )
        .unwrap();
        let mut errors = Vec::new();
        links(&tree, &root.join("src/index.md"), &root, &mut errors);
        assert_eq!(errors.len(), 3, "{errors:?}");
        for (msg, file) in errors.iter().zip(["bad.md", "bad.png", "bad.svg"]) {
            assert!(msg.ends_with(file), "{msg}");
        }
    }
}
