//! Tests for the design-variable resolver.
//!
//! Split out of the `variables_resolve` spine (800-line file ceiling).

use super::*;

use jian_ops_schema::variable::{ThemedValue, VariableKind};

fn color_var(value: VariableValue) -> VariableDefinition {
    VariableDefinition {
        kind: VariableKind::Color,
        value,
    }
}

fn vars_with(name: &str, def: VariableDefinition) -> Vars {
    let mut vars = Vars::new();
    vars.insert(name.to_string(), def);
    vars
}

fn doc_from(json: &str) -> PenDocument {
    jian_ops_schema::load_str(json)
        .expect("fixture parses")
        .value
}

#[test]
fn scalar_ref_resolves_and_non_ref_passes_through() {
    let vars = vars_with(
        "brand",
        color_var(VariableValue::Scalar(VariableScalar::Str("#ff8800".into()))),
    );
    let theme = Theme::new();
    assert_eq!(
        resolve_color_ref("$brand", Some(&vars), &theme),
        Some("#ff8800".to_string())
    );
    assert_eq!(
        resolve_color_ref("#123456", Some(&vars), &theme),
        Some("#123456".to_string())
    );
}

#[test]
fn themed_ref_matches_active_then_falls_back_to_first_entry() {
    let entries = vec![
        ThemedValue {
            theme: Some(BTreeMap::from([("Mode".to_string(), "Light".to_string())])),
            value: VariableScalar::Str("#ffffff".into()),
        },
        ThemedValue {
            theme: Some(BTreeMap::from([("Mode".to_string(), "Dark".to_string())])),
            value: VariableScalar::Str("#000000".into()),
        },
    ];
    let vars = vars_with("surface", color_var(VariableValue::Themed(entries)));
    let dark = Theme::from([("Mode".to_string(), "Dark".to_string())]);
    assert_eq!(
        resolve_color_ref("$surface", Some(&vars), &dark),
        Some("#000000".to_string())
    );
    // Empty active theme: fully-themed list still resolves to
    // the FIRST entry (the post-load state before any axis pick).
    assert_eq!(
        resolve_color_ref("$surface", Some(&vars), &Theme::new()),
        Some("#ffffff".to_string())
    );
}

#[test]
fn unknown_token_falls_back_to_semantic_palette_per_mode() {
    let theme_light = Theme::new();
    assert_eq!(
        resolve_color_ref("$color-surface", None, &theme_light),
        Some("#FFFFFF".to_string())
    );
    let theme_dark = Theme::from([("Mode".to_string(), "Dark".to_string())]);
    assert_eq!(
        resolve_color_ref("$color-surface", None, &theme_dark),
        Some("#1E293B".to_string())
    );
    assert_eq!(
        resolve_numeric_ref("$spacing-2", None, &theme_light),
        Some(8.0)
    );
    assert_eq!(resolve_color_ref("$not-a-token", None, &theme_light), None);
}

#[test]
fn nested_namespaced_ref_resolves_against_literal_keyed_var() {
    // Pencil emits namespaced tokens like `$surface/surface` and
    // keys its variable table with the same literal nested string.
    // `strip_prefix('$')` + a direct `vars.get("surface/surface")`
    // hit already resolves them — no slash special-casing needed.
    // This is the exact fill the converted Pencil cards carry, so
    // it guards the resolver against a future nested-token regress.
    let vars = vars_with(
        "surface/surface",
        color_var(VariableValue::Scalar(VariableScalar::Str("#f5f5f5".into()))),
    );
    let theme = Theme::new();
    assert_eq!(
        resolve_color_ref("$surface/surface", Some(&vars), &theme),
        Some("#f5f5f5".to_string())
    );
    // A flat token sharing no slash still resolves unchanged.
    let flat = vars_with(
        "accent",
        color_var(VariableValue::Scalar(VariableScalar::Str("#2563eb".into()))),
    );
    assert_eq!(
        resolve_color_ref("$accent", Some(&flat), &theme),
        Some("#2563eb".to_string())
    );
}

#[test]
fn circular_ref_is_guarded() {
    let vars = vars_with(
        "loop",
        color_var(VariableValue::Scalar(VariableScalar::Str("$loop".into()))),
    );
    assert_eq!(resolve_color_ref("$loop", Some(&vars), &Theme::new()), None);
}

#[test]
fn document_pass_resolves_loaded_fill_and_gap_refs() {
    // The exact P0 repro: a TS-authored doc whose fill is a
    // `$ref` string and whose gap is a `$spacing` token must
    // render concrete values with NO transient editor cache.
    let mut doc = doc_from(
        r##"{"version":"1.0.0","variables":{"brand":{"type":"color","value":"#ff8800"}},
            "children":[{"type":"frame","id":"f1","name":"f1","x":0,"y":0,"width":100,"height":50,
              "fill":[{"type":"solid","color":"$brand"}],"layout":"vertical","gap":"$spacing-2",
              "children":[{"type":"text","id":"t1","name":"t1","content":"$brand"}]}]}"##,
    );
    doc = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Frame(frame) = &doc.children[0] else {
        panic!("frame survives");
    };
    let Some(PenFill::Solid(body)) = frame.container.fill.as_ref().and_then(|f| f.first()) else {
        panic!("solid fill survives");
    };
    assert_eq!(body.color, "#ff8800");
    assert_eq!(
        frame.container.gap,
        Some(NumberOrExpression::Number(8.0)),
        "palette spacing token resolves for the flex solver"
    );
    let Some(PenNode::Text(text)) = frame.children.as_ref().and_then(|c| c.first()) else {
        panic!("text child survives");
    };
    assert_eq!(text.content, TextContent::Plain("#ff8800".to_string()));
}

#[test]
fn replace_refs_renames_tokens_and_freezes_values_on_delete() {
    let mut doc = doc_from(
        r##"{"version":"1.0.0","variables":{"brand":{"type":"color","value":"#ff8800"}},
            "children":[{"type":"rectangle","id":"r1","name":"r1","x":0,"y":0,"width":10,"height":10,
              "fill":[{"type":"solid","color":"$brand"}]}]}"##,
    );
    let vars = doc.variables.clone();
    // Rename: `$brand` → `$primary`.
    replace_variable_refs_in_tree(
        &mut doc.children,
        "brand",
        Some("primary"),
        vars.as_ref(),
        &Theme::new(),
    );
    let fill_color = |doc: &PenDocument| -> String {
        let PenNode::Rectangle(r) = &doc.children[0] else {
            panic!("rect survives");
        };
        let Some(PenFill::Solid(body)) = r.container.fill.as_ref().and_then(|f| f.first()) else {
            panic!("solid fill survives");
        };
        body.color.clone()
    };
    assert_eq!(fill_color(&doc), "$primary");
    // Delete (`new = None`): freeze the resolved concrete value.
    let mut renamed_vars = Vars::new();
    renamed_vars.insert(
        "primary".to_string(),
        color_var(VariableValue::Scalar(VariableScalar::Str("#ff8800".into()))),
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "primary",
        None,
        Some(&renamed_vars),
        &Theme::new(),
    );
    assert_eq!(fill_color(&doc), "#ff8800");
}

#[test]
fn effective_theme_layers_active_over_axis_defaults() {
    let doc = doc_from(
        r#"{"version":"1.0.0","themes":{"Mode":["Light","Dark"],"Density":["Comfort","Compact"]},"children":[]}"#,
    );
    let active = Theme::from([("Mode".to_string(), "Dark".to_string())]);
    let theme = effective_theme(&doc, &active);
    assert_eq!(theme.get("Mode"), Some(&"Dark".to_string()));
    assert_eq!(theme.get("Density"), Some(&"Comfort".to_string()));
}

#[test]
fn string_variable_font_family_resolves_for_canvas_and_keeps_links() {
    let doc = doc_from(
        r##"{"version":"1.0.0","variables":{"pc-font":{"type":"string","value":"Noto Sans SC"}},
            "children":[
              {"type":"text","id":"t","content":"hi","fontFamily":"$pc-font"},
              {"type":"text","id":"u","content":"hi","fontFamily":"$missing-font"},
              {"type":"text","id":"s","content":[{"text":"hello","fontFamily":"$pc-font"}]}
            ]}"##,
    );
    let saved = serde_json::to_string(&doc).expect("serialize");
    assert!(saved.contains(r#""fontFamily":"$pc-font""#), "{saved}");
    assert!(document_has_tokens(&doc));
    assert!(roots_have_tokens(&doc.children));

    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Text(plain) = &resolved.children[0] else {
        panic!("text survives");
    };
    assert_eq!(plain.font_family.as_deref(), Some("Noto Sans SC"));
    let PenNode::Text(missing) = &resolved.children[1] else {
        panic!("text survives");
    };
    assert_eq!(missing.font_family, None);
    let PenNode::Text(styled) = &resolved.children[2] else {
        panic!("text survives");
    };
    let TextContent::Styled(segments) = &styled.content else {
        panic!("styled segments survive");
    };
    assert_eq!(segments[0].font_family.as_deref(), Some("Noto Sans SC"));
    // The canvas clone is resolved; the authored document keeps its links.
    assert!(serde_json::to_string(&doc)
        .expect("serialize")
        .contains("$pc-font"));
}

#[test]
fn replace_refs_renames_and_freezes_font_family_links() {
    let mut doc = doc_from(
        r##"{"version":"1.0.0","variables":{"font-ui":{"type":"string","value":"Noto Sans SC"}},
            "children":[{"type":"text","id":"t","content":"hi","fontFamily":"$font-ui"},
              {"type":"text","id":"s","content":[{"text":"x","fontFamily":"$font-ui"}]}]}"##,
    );
    let vars = doc.variables.clone();
    replace_variable_refs_in_tree(
        &mut doc.children,
        "font-ui",
        Some("font-sans"),
        vars.as_ref(),
        &Theme::new(),
    );
    let PenNode::Text(plain) = &doc.children[0] else {
        panic!("text survives");
    };
    assert_eq!(plain.font_family.as_deref(), Some("$font-sans"));
    let PenNode::Text(styled) = &doc.children[1] else {
        panic!("text survives");
    };
    let TextContent::Styled(segments) = &styled.content else {
        panic!("styled segments survive");
    };
    assert_eq!(segments[0].font_family.as_deref(), Some("$font-sans"));

    let mut renamed = Vars::new();
    renamed.insert(
        "font-sans".to_string(),
        VariableDefinition {
            kind: VariableKind::String,
            value: VariableValue::Scalar(VariableScalar::Str("Noto Sans SC".into())),
        },
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "font-sans",
        None,
        Some(&renamed),
        &Theme::new(),
    );
    let PenNode::Text(plain) = &doc.children[0] else {
        panic!("text survives");
    };
    assert_eq!(plain.font_family.as_deref(), Some("Noto Sans SC"));
    let PenNode::Text(styled) = &doc.children[1] else {
        panic!("text survives");
    };
    let TextContent::Styled(segments) = &styled.content else {
        panic!("styled segments survive");
    };
    assert_eq!(segments[0].font_family.as_deref(), Some("Noto Sans SC"));
}

fn number_var(n: f64) -> VariableDefinition {
    VariableDefinition {
        kind: VariableKind::Number,
        value: VariableValue::Scalar(VariableScalar::Num(n)),
    }
}

#[test]
fn document_pass_resolves_and_roundtrips_font_size_and_radius_refs() {
    let doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "font-body":{"type":"number","value":16},
            "line-body":{"type":"number","value":1.5},
            "radius-md":{"type":"number","value":12}
          },
          "children":[{"type":"frame","id":"f1","name":"f1","x":0,"y":0,
            "width":100,"height":50,"cornerRadius":"$radius-md",
            "children":[{"type":"text","id":"t1","name":"t1","content":"Hello",
              "fontSize":"$font-body","lineHeight":"$line-body"}]}]}"##,
    );
    // The schema parses and re-serializes all refs without flattening them.
    let saved = serde_json::to_string(&doc).expect("serialize");
    assert!(saved.contains(r#""fontSize":"$font-body""#), "{saved}");
    assert!(saved.contains(r#""lineHeight":"$line-body""#), "{saved}");
    assert!(saved.contains(r#""cornerRadius":"$radius-md""#), "{saved}");
    assert!(document_has_tokens(&doc));
    assert!(roots_have_tokens(&doc.children));

    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Frame(frame) = &resolved.children[0] else {
        panic!("frame survives");
    };
    let Some(radius) = frame.container.corner_radius.as_ref() else {
        panic!("radius survives");
    };
    assert_eq!(radius.uniform_px(), Some(12.0));
    let Some(PenNode::Text(text)) = frame.children.as_ref().and_then(|c| c.first()) else {
        panic!("text survives");
    };
    assert_eq!(text.font_size_px(), Some(16.0));
    assert_eq!(text.line_height_value(), Some(1.5));
    let out = serde_json::to_string(&resolved).expect("serialize resolved");
    assert!(out.contains(r#""fontSize":16.0"#), "{out}");
    assert!(out.contains(r#""lineHeight":1.5"#), "{out}");
    assert!(out.contains(r#""cornerRadius":12.0"#), "{out}");
    // Resolution only mutates the canvas clone; the authored document keeps
    // its live links.
    let original = serde_json::to_string(&doc).expect("serialize original");
    assert!(original.contains("$font-body"), "{original}");
    assert!(original.contains("$line-body"), "{original}");
    assert!(original.contains("$radius-md"), "{original}");
}

#[test]
fn unresolved_font_size_and_radius_refs_fall_back_safely() {
    let doc = doc_from(
        r##"{"version":"1.0.0","children":[{"type":"frame","id":"f1","width":10,
          "height":10,"cornerRadius":"$missing","children":[
            {"type":"text","id":"t1","content":"x","fontSize":"$missing",
             "lineHeight":"$missing"}]}]}"##,
    );
    assert!(document_has_tokens(&doc));
    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Frame(frame) = &resolved.children[0] else {
        panic!("frame survives");
    };
    assert_eq!(
        frame
            .container
            .corner_radius
            .as_ref()
            .and_then(|r| r.uniform_px()),
        Some(0.0),
        "unresolved radius paints square"
    );
    let Some(PenNode::Text(text)) = frame.children.as_ref().and_then(|c| c.first()) else {
        panic!("text survives");
    };
    assert_eq!(text.font_size_px(), None, "unresolved size uses default");
    assert_eq!(
        text.line_height_value(),
        None,
        "unresolved line height uses default"
    );
}

#[test]
fn replace_refs_renames_and_freezes_font_size_and_radius_links() {
    let mut doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "font-body":{"type":"number","value":16},
            "line-body":{"type":"number","value":1.5},
            "radius-md":{"type":"number","value":12}
          },
          "children":[{"type":"frame","id":"f1","width":10,"height":10,
            "cornerRadius":"$radius-md","children":[
              {"type":"text","id":"t1","content":"x","fontSize":"$font-body",
               "lineHeight":"$line-body"}]}]}"##,
    );
    let vars = doc.variables.clone();
    replace_variable_refs_in_tree(
        &mut doc.children,
        "font-body",
        Some("font-lead"),
        vars.as_ref(),
        &Theme::new(),
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "radius-md",
        Some("radius-lg"),
        vars.as_ref(),
        &Theme::new(),
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "line-body",
        Some("line-lead"),
        vars.as_ref(),
        &Theme::new(),
    );
    let PenNode::Frame(frame) = &doc.children[0] else {
        panic!("frame survives");
    };
    assert!(matches!(
        frame.container.corner_radius,
        Some(jian_ops_schema::node::CornerRadius::Expression(ref e)) if e == "$radius-lg"
    ));
    let Some(PenNode::Text(text)) = frame.children.as_ref().and_then(|c| c.first()) else {
        panic!("text survives");
    };
    assert_eq!(
        text.font_size,
        Some(NumberOrExpression::Expression("$font-lead".into()))
    );
    assert_eq!(
        text.line_height,
        Some(NumberOrExpression::Expression("$line-lead".into()))
    );

    // Delete freezes the current numeric value into the document.
    let mut renamed = vars.clone().unwrap_or_default();
    renamed.insert("font-lead".to_string(), number_var(18.0));
    renamed.insert("line-lead".to_string(), number_var(1.8));
    renamed.insert("radius-lg".to_string(), number_var(20.0));
    replace_variable_refs_in_tree(
        &mut doc.children,
        "font-lead",
        None,
        Some(&renamed),
        &Theme::new(),
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "radius-lg",
        None,
        Some(&renamed),
        &Theme::new(),
    );
    replace_variable_refs_in_tree(
        &mut doc.children,
        "line-lead",
        None,
        Some(&renamed),
        &Theme::new(),
    );
    let PenNode::Frame(frame) = &doc.children[0] else {
        panic!("frame survives");
    };
    assert_eq!(
        frame
            .container
            .corner_radius
            .as_ref()
            .and_then(|r| r.uniform_px()),
        Some(20.0)
    );
    let Some(PenNode::Text(text)) = frame.children.as_ref().and_then(|c| c.first()) else {
        panic!("text survives");
    };
    assert_eq!(text.font_size_px(), Some(18.0));
    assert_eq!(text.line_height_value(), Some(1.8));
}

#[test]
fn document_pass_resolves_and_roundtrips_stroke_and_shadow_refs() {
    let doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "stroke-card":{"type":"number","value":3},
            "shadow-x":{"type":"number","value":2},
            "shadow-y":{"type":"number","value":5},
            "shadow-blur":{"type":"number","value":9},
            "shadow-spread":{"type":"number","value":1.5}
          },
          "children":[{"type":"rectangle","id":"r1","width":100,"height":60,
            "stroke":{"thickness":"$stroke-card","fill":[{"type":"solid","color":"#000000"}]},
            "effects":[{"type":"shadow","offsetX":"$shadow-x","offsetY":"$shadow-y",
              "blur":"$shadow-blur","spread":"$shadow-spread","color":"#00000040"}]}]}"##,
    );
    let saved = serde_json::to_string(&doc).expect("serialize");
    assert!(saved.contains(r#""thickness":"$stroke-card""#), "{saved}");
    assert!(saved.contains(r#""offsetY":"$shadow-y""#), "{saved}");
    assert!(saved.contains(r#""blur":"$shadow-blur""#), "{saved}");
    assert!(document_has_tokens(&doc));
    assert!(roots_have_tokens(&doc.children));

    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Rectangle(rect) = &resolved.children[0] else {
        panic!("rectangle survives");
    };
    assert_eq!(
        rect.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Uniform(3.0))
    );
    let Some(PenEffect::Shadow(shadow)) = rect.container.effects.as_ref().and_then(|e| e.first())
    else {
        panic!("shadow survives");
    };
    assert_eq!(shadow.offset_x, NumberOrExpression::Number(2.0));
    assert_eq!(shadow.offset_y, NumberOrExpression::Number(5.0));
    assert_eq!(shadow.blur, NumberOrExpression::Number(9.0));
    assert_eq!(shadow.spread, NumberOrExpression::Number(1.5));
    let out = serde_json::to_string(&resolved).expect("serialize resolved");
    assert!(out.contains(r#""thickness":3.0"#), "{out}");
    assert!(out.contains(r#""offsetY":5.0"#), "{out}");
    assert!(out.contains(r#""blur":9.0"#), "{out}");
    let original = serde_json::to_string(&doc).expect("serialize original");
    assert!(original.contains("$stroke-card"), "{original}");
    assert!(original.contains("$shadow-y"), "{original}");
}

#[test]
fn unresolved_stroke_and_shadow_refs_fall_back_safely() {
    let doc = doc_from(
        r##"{"version":"1.0.0","children":[{"type":"rectangle","id":"r1",
          "width":10,"height":10,"stroke":{"thickness":"$missing"},
          "effects":[{"type":"shadow","offsetX":"$missing","offsetY":"$missing",
            "blur":"$missing","spread":"$missing","color":"#00000040"}]}]}"##,
    );
    assert!(document_has_tokens(&doc));
    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Rectangle(rect) = &resolved.children[0] else {
        panic!("rectangle survives");
    };
    assert_eq!(
        rect.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Uniform(0.0)),
        "unresolved stroke paints no width"
    );
    let Some(PenEffect::Shadow(shadow)) = rect.container.effects.as_ref().and_then(|e| e.first())
    else {
        panic!("shadow survives");
    };
    assert_eq!(shadow.offset_x_px(), 0.0);
    assert_eq!(shadow.offset_y_px(), 0.0);
    assert_eq!(shadow.blur_px(), 0.0);
    assert_eq!(shadow.spread_px(), 0.0);
}

#[test]
fn replace_refs_renames_and_freezes_stroke_and_shadow_links() {
    let mut doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "stroke-card":{"type":"number","value":3},
            "shadow-x":{"type":"number","value":2},
            "shadow-y":{"type":"number","value":5},
            "shadow-blur":{"type":"number","value":9},
            "shadow-spread":{"type":"number","value":1.5}
          },
          "children":[{"type":"rectangle","id":"r1","width":10,"height":10,
            "stroke":{"thickness":"$stroke-card"},
            "effects":[{"type":"shadow","offsetX":"$shadow-x","offsetY":"$shadow-y",
              "blur":"$shadow-blur","spread":"$shadow-spread","color":"#00000040"}]}]}"##,
    );
    let vars = doc.variables.clone();
    for (old, new) in [
        ("stroke-card", "stroke-lg"),
        ("shadow-x", "shadow-x-lg"),
        ("shadow-y", "shadow-y-lg"),
        ("shadow-blur", "shadow-blur-lg"),
        ("shadow-spread", "shadow-spread-lg"),
    ] {
        replace_variable_refs_in_tree(
            &mut doc.children,
            old,
            Some(new),
            vars.as_ref(),
            &Theme::new(),
        );
    }
    let PenNode::Rectangle(rect) = &doc.children[0] else {
        panic!("rectangle survives");
    };
    assert_eq!(
        rect.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Expression("$stroke-lg".into()))
    );
    let Some(PenEffect::Shadow(shadow)) = rect.container.effects.as_ref().and_then(|e| e.first())
    else {
        panic!("shadow survives");
    };
    assert_eq!(
        shadow.offset_x,
        NumberOrExpression::Expression("$shadow-x-lg".into())
    );
    assert_eq!(
        shadow.offset_y,
        NumberOrExpression::Expression("$shadow-y-lg".into())
    );
    assert_eq!(
        shadow.blur,
        NumberOrExpression::Expression("$shadow-blur-lg".into())
    );
    assert_eq!(
        shadow.spread,
        NumberOrExpression::Expression("$shadow-spread-lg".into())
    );

    let mut renamed = vars.unwrap_or_default();
    for (name, value) in [
        ("stroke-lg", 4.0),
        ("shadow-x-lg", 1.0),
        ("shadow-y-lg", 7.0),
        ("shadow-blur-lg", 12.0),
        ("shadow-spread-lg", 2.0),
    ] {
        renamed.insert(name.to_string(), number_var(value));
    }
    for name in [
        "stroke-lg",
        "shadow-x-lg",
        "shadow-y-lg",
        "shadow-blur-lg",
        "shadow-spread-lg",
    ] {
        replace_variable_refs_in_tree(&mut doc.children, name, None, Some(&renamed), &Theme::new());
    }
    let PenNode::Rectangle(rect) = &doc.children[0] else {
        panic!("rectangle survives");
    };
    assert_eq!(
        rect.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Uniform(4.0))
    );
    let Some(PenEffect::Shadow(shadow)) = rect.container.effects.as_ref().and_then(|e| e.first())
    else {
        panic!("shadow survives");
    };
    assert_eq!(shadow.offset_x_px(), 1.0);
    assert_eq!(shadow.offset_y_px(), 7.0);
    assert_eq!(shadow.blur_px(), 12.0);
    assert_eq!(shadow.spread_px(), 2.0);
}

#[test]
fn resolves_per_corner_radii_and_per_side_stroke_lists_from_op_json() {
    use jian_ops_schema::node::container::CornerRadius;
    use jian_ops_schema::style::SidedThickness;

    let doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "r-tl":{"type":"number","value":4},
            "r-tr":{"type":"number","value":12},
            "stroke-top":{"type":"number","value":1},
            "stroke-bottom":{"type":"number","value":5},
            "stroke-left":{"type":"number","value":2}
          },
          "pages":[{"id":"p","name":"P","children":[
            {"type":"rectangle","id":"list","width":160,"height":80,
             "cornerRadius":["$r-tl","$r-tr",16,16],
             "stroke":{"thickness":["$stroke-top",3,"$stroke-bottom",4],
               "fill":[{"type":"solid","color":"#111111"}]}},
            {"type":"rectangle","id":"named","width":160,"height":80,
             "cornerRadius":["$r-tl",0,0,0],
             "stroke":{"thickness":{"top":"$stroke-top","right":3,
               "bottom":"$stroke-bottom","left":"$stroke-left"},
               "fill":[{"type":"solid","color":"#111111"}]}}
          ]}],"children":[]}"##,
    );
    let saved = serde_json::to_string(&doc).expect("serialize");
    assert!(
        saved.contains(r#""cornerRadius":["$r-tl","$r-tr",16.0,16.0]"#),
        "{saved}"
    );
    assert!(
        saved.contains(r#""thickness":["$stroke-top",3.0,"$stroke-bottom",4.0]"#),
        "{saved}"
    );
    assert!(document_has_tokens(&doc));
    let page_children = &doc.pages.as_ref().expect("pages")[0].children;
    assert!(roots_have_tokens(page_children));

    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let resolved_children = &resolved.pages.as_ref().expect("pages")[0].children;
    let PenNode::Rectangle(list) = &resolved_children[0] else {
        panic!("list rectangle survives");
    };
    assert_eq!(
        list.container.corner_radius,
        Some(CornerRadius::PerCorner([4.0, 12.0, 16.0, 16.0]))
    );
    assert_eq!(
        list.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::PerSide([1.0, 3.0, 5.0, 4.0]))
    );
    let PenNode::Rectangle(named) = &resolved_children[1] else {
        panic!("named rectangle survives");
    };
    assert_eq!(
        named.container.corner_radius,
        Some(CornerRadius::PerCorner([4.0, 0.0, 0.0, 0.0]))
    );
    assert_eq!(
        named.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Sided(SidedThickness {
            top: Some(1.0),
            right: Some(3.0),
            bottom: Some(5.0),
            left: Some(2.0),
        }))
    );

    let out = serde_json::to_string(&resolved).expect("serialize resolved");
    assert!(
        out.contains(r#""cornerRadius":[4.0,12.0,16.0,16.0]"#),
        "{out}"
    );
    assert!(out.contains(r#""thickness":[1.0,3.0,5.0,4.0]"#), "{out}");
    assert!(
        out.contains(r#""thickness":{"top":1.0,"right":3.0,"bottom":5.0,"left":2.0}"#),
        "{out}"
    );

    // Resolution only mutates the canvas clone; the authored `.op` keeps
    // every live reference so rename/delete/detector flows still see them.
    let original = serde_json::to_string(&doc).expect("serialize original");
    assert!(
        original.contains(r#""cornerRadius":["$r-tl","$r-tr",16.0,16.0]"#),
        "{original}"
    );
    assert!(
        original.contains(r#""thickness":["$stroke-top",3.0,"$stroke-bottom",4.0]"#),
        "{original}"
    );
    assert!(original.contains(r#""top":"$stroke-top""#), "{original}");
}

#[test]
fn unresolved_per_corner_and_per_side_refs_fall_back_safely() {
    use jian_ops_schema::node::container::CornerRadius;
    use jian_ops_schema::style::SidedThickness;

    let doc = doc_from(
        r##"{"version":"1.0.0","children":[
          {"type":"rectangle","id":"list","width":100,"height":60,
           "cornerRadius":["$missing",8,16,"$gone"],
           "stroke":{"thickness":["$missing",2,"$gone",4]}},
          {"type":"rectangle","id":"named","width":100,"height":60,
           "cornerRadius":[0,0,0,0],
           "stroke":{"thickness":{"top":"$missing","right":2,"bottom":"$gone","left":4}}}
        ]}"##,
    );
    assert!(document_has_tokens(&doc));
    let resolved = resolve_document_for_canvas(&doc, &Theme::new());
    let PenNode::Rectangle(list) = &resolved.children[0] else {
        panic!("list rectangle survives");
    };
    assert_eq!(
        list.container.corner_radius,
        Some(CornerRadius::PerCorner([0.0, 8.0, 16.0, 0.0]))
    );
    assert_eq!(
        list.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::PerSide([0.0, 2.0, 0.0, 4.0]))
    );
    let PenNode::Rectangle(named) = &resolved.children[1] else {
        panic!("named rectangle survives");
    };
    assert_eq!(
        named.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Sided(SidedThickness {
            top: Some(0.0),
            right: Some(2.0),
            bottom: Some(0.0),
            left: Some(4.0),
        }))
    );
    let original = serde_json::to_string(&doc).expect("serialize original");
    assert!(original.contains(r#""$missing""#), "{original}");
    assert!(original.contains(r#""$gone""#), "{original}");
}

#[test]
fn replace_refs_renames_and_freezes_per_corner_and_per_side_links() {
    use jian_ops_schema::node::container::CornerRadius;
    use jian_ops_schema::style::SidedThickness;

    let mut doc = doc_from(
        r##"{"version":"1.0.0",
          "variables":{
            "r-tl":{"type":"number","value":4},
            "r-tr":{"type":"number","value":12},
            "stroke-top":{"type":"number","value":1},
            "stroke-bottom":{"type":"number","value":5}
          },
          "children":[
            {"type":"rectangle","id":"list","width":100,"height":60,
             "cornerRadius":["$r-tl","$r-tr",16,16],
             "stroke":{"thickness":["$stroke-top",3,"$stroke-bottom",4]}},
            {"type":"rectangle","id":"named","width":100,"height":60,
             "stroke":{"thickness":{"top":"$stroke-top","right":3,
               "bottom":"$stroke-bottom","left":4}}}
          ]}"##,
    );
    let vars = doc.variables.clone();
    for (old, new) in [
        ("r-tl", "r-tl-lg"),
        ("r-tr", "r-tr-lg"),
        ("stroke-top", "stroke-top-lg"),
        ("stroke-bottom", "stroke-bottom-lg"),
    ] {
        replace_variable_refs_in_tree(
            &mut doc.children,
            old,
            Some(new),
            vars.as_ref(),
            &Theme::new(),
        );
    }
    let PenNode::Rectangle(list) = &doc.children[0] else {
        panic!("list rectangle survives");
    };
    assert!(matches!(
        &list.container.corner_radius,
        Some(CornerRadius::PerCornerExpressions(entries))
            if entries[0] == NumberOrExpression::Expression("$r-tl-lg".into())
                && entries[1] == NumberOrExpression::Expression("$r-tr-lg".into())
                && entries[2] == NumberOrExpression::Number(16.0)
                && entries[3] == NumberOrExpression::Number(16.0)
    ));
    assert!(matches!(
        list.container.stroke.as_ref().map(|s| &s.thickness),
        Some(StrokeThickness::PerSideExpressions(entries))
            if entries[0] == NumberOrExpression::Expression("$stroke-top-lg".into())
                && entries[1] == NumberOrExpression::Number(3.0)
                && entries[2] == NumberOrExpression::Expression("$stroke-bottom-lg".into())
                && entries[3] == NumberOrExpression::Number(4.0)
    ));
    let PenNode::Rectangle(named) = &doc.children[1] else {
        panic!("named rectangle survives");
    };
    assert!(matches!(
        named.container.stroke.as_ref().map(|s| &s.thickness),
        Some(StrokeThickness::SidedExpressions(sides))
            if sides.top == Some(NumberOrExpression::Expression("$stroke-top-lg".into()))
                && sides.right == Some(NumberOrExpression::Number(3.0))
                && sides.bottom == Some(NumberOrExpression::Expression("$stroke-bottom-lg".into()))
                && sides.left == Some(NumberOrExpression::Number(4.0))
    ));

    // Delete freezes the current numeric value into every array/object slot.
    let mut renamed = vars.unwrap_or_default();
    for (name, value) in [
        ("r-tl-lg", 6.0),
        ("r-tr-lg", 14.0),
        ("stroke-top-lg", 2.0),
        ("stroke-bottom-lg", 7.0),
    ] {
        renamed.insert(name.to_string(), number_var(value));
    }
    for name in ["r-tl-lg", "r-tr-lg", "stroke-top-lg", "stroke-bottom-lg"] {
        replace_variable_refs_in_tree(&mut doc.children, name, None, Some(&renamed), &Theme::new());
    }
    let PenNode::Rectangle(list) = &doc.children[0] else {
        panic!("list rectangle survives");
    };
    assert_eq!(
        list.container.corner_radius,
        Some(CornerRadius::PerCorner([6.0, 14.0, 16.0, 16.0]))
    );
    assert_eq!(
        list.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::PerSide([2.0, 3.0, 7.0, 4.0]))
    );
    let PenNode::Rectangle(named) = &doc.children[1] else {
        panic!("named rectangle survives");
    };
    assert_eq!(
        named.container.stroke.as_ref().map(|s| &s.thickness),
        Some(&StrokeThickness::Sided(SidedThickness {
            top: Some(2.0),
            right: Some(3.0),
            bottom: Some(7.0),
            left: Some(4.0),
        }))
    );
}
