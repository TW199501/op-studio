//! In-place `$variable` reference rewriting across a node tree — used
//! when a variable is renamed or deleted.

use super::*;

/// Replace every `$old` token in the tree with `$new` (rename) or
/// its resolved concrete value (`new == None`, delete) — the TS
/// `replaceVariableRefsInTree` walk. Numeric refs that fail to
/// resolve keep the dangling token (TS keeps `val` likewise).
pub fn replace_variable_refs_in_tree(
    nodes: &mut [PenNode],
    old: &str,
    new: Option<&str>,
    vars: Option<&Vars>,
    theme: &Theme,
) {
    let token = format!("${old}");
    for node in nodes {
        replace_in_node(node, &token, new, vars, theme);
    }
}

fn replace_color(
    value: &mut String,
    token: &str,
    new: Option<&str>,
    vars: Option<&Vars>,
    theme: &Theme,
) {
    if value != token {
        return;
    }
    match new {
        Some(new) => *value = format!("${new}"),
        None => {
            if let Some(VariableScalar::Str(resolved)) = resolve_variable_ref(token, vars, theme) {
                *value = resolved;
            }
        }
    }
}

/// Rewrite a `fontFamily` string slot: rename keeps the `$ref` link, delete
/// writes the resolved family (or clears an unresolvable ref so paint falls
/// back to the default family).
fn replace_font_family(
    slot: &mut Option<String>,
    token: &str,
    new: Option<&str>,
    vars: Option<&Vars>,
    theme: &Theme,
) {
    let Some(family) = slot.as_deref() else {
        return;
    };
    if family.trim() != token {
        return;
    }
    *slot = match new {
        Some(new) => Some(format!("${new}")),
        None => resolve_font_family_ref(token, vars, theme),
    };
}

fn replace_in_node(
    node: &mut PenNode,
    token: &str,
    new: Option<&str>,
    vars: Option<&Vars>,
    theme: &Theme,
) {
    // Opacity / gap / padding expressions.
    let replace_expr = |value: &mut NumberOrExpression| {
        if let NumberOrExpression::Expression(expr) = value {
            if expr == token {
                match new {
                    Some(new) => *expr = format!("${new}"),
                    None => {
                        if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                            *value = NumberOrExpression::Number(n);
                        }
                    }
                }
            }
        }
    };
    if let Some(opacity) = node.base_mut().opacity.as_mut() {
        replace_expr(opacity);
    }
    if let Some(container) = node_container_mut(node) {
        if let Some(gap) = container.gap.as_mut() {
            replace_expr(gap);
        }
        if let Some(Padding::Expression(expr)) = container.padding.as_mut() {
            if expr == token {
                match new {
                    Some(new) => *expr = format!("${new}"),
                    None => {
                        if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                            container.padding = Some(Padding::Uniform(n));
                        }
                    }
                }
            }
        }
    }
    // `$variable` corner radii (containers + images) and text font size —
    // rename keeps the link, delete bakes in the current value. Mixed
    // per-corner arrays rewrite entry by entry and collapse to the numeric
    // `PerCorner` variant once no expression remains.
    let replace_radius = |radius: &mut Option<jian_ops_schema::node::CornerRadius>| {
        use jian_ops_schema::node::CornerRadius;
        match radius.as_mut() {
            Some(CornerRadius::Expression(expr)) => {
                if expr == token {
                    match new {
                        Some(new) => *expr = format!("${new}"),
                        None => {
                            if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                                *radius = Some(CornerRadius::Uniform(n));
                            }
                        }
                    }
                }
            }
            Some(CornerRadius::PerCornerExpressions(entries)) => {
                let mut touched = false;
                for entry in entries.iter_mut() {
                    if let NumberOrExpression::Expression(expr) = entry {
                        if expr == token {
                            touched = true;
                            match new {
                                Some(new) => *expr = format!("${new}"),
                                None => {
                                    if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                                        *entry = NumberOrExpression::Number(n);
                                    }
                                }
                            }
                        }
                    }
                }
                if touched {
                    let corners = entries
                        .iter()
                        .map(|entry| entry.as_number())
                        .collect::<Option<Vec<f64>>>();
                    if let Some(corners) = corners {
                        if let Ok(corners) = <[f64; 4]>::try_from(corners) {
                            *radius = Some(CornerRadius::PerCorner(corners));
                        }
                    }
                }
            }
            _ => {}
        }
    };
    if let Some(container) = node_container_mut(node) {
        replace_radius(&mut container.corner_radius);
    }
    if let PenNode::Image(image) = node {
        replace_radius(&mut image.corner_radius);
    }
    if let PenNode::Text(text) = node {
        if let Some(size) = text.font_size.as_mut() {
            replace_expr(size);
        }
        if let Some(line_height) = text.line_height.as_mut() {
            replace_expr(line_height);
        }
    }
    // Fills + stroke fills + shadow colours.
    if let Some(fills) = node_fills_opt_mut(node) {
        for fill in fills {
            replace_in_fill(fill, token, new, vars, theme);
        }
    }
    if let Some(stroke) = node_stroke_mut(node) {
        if let Some(stroke) = stroke.as_mut() {
            use jian_ops_schema::style::{SidedThickness, StrokeThickness};
            let replace_thickness_entry = |entry: &mut NumberOrExpression| -> bool {
                if let NumberOrExpression::Expression(expr) = entry {
                    if expr == token {
                        match new {
                            Some(new) => *expr = format!("${new}"),
                            None => {
                                if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                                    *entry = NumberOrExpression::Number(n);
                                }
                            }
                        }
                        return true;
                    }
                }
                false
            };
            match &mut stroke.thickness {
                StrokeThickness::Expression(expr) => {
                    if expr == token {
                        match new {
                            Some(new) => *expr = format!("${new}"),
                            None => {
                                if let Some(n) = resolve_numeric_ref(token, vars, theme) {
                                    stroke.thickness = StrokeThickness::Uniform(n as f32);
                                }
                            }
                        }
                    }
                }
                StrokeThickness::PerSideExpressions(entries) => {
                    let mut touched = false;
                    for entry in entries.iter_mut() {
                        touched |= replace_thickness_entry(entry);
                    }
                    if touched {
                        let widths = entries
                            .iter()
                            .map(|entry| entry.as_number().map(|n| n as f32))
                            .collect::<Option<Vec<f32>>>();
                        if let Some(widths) = widths {
                            if let Ok(widths) = <[f32; 4]>::try_from(widths) {
                                stroke.thickness = StrokeThickness::PerSide(widths);
                            }
                        }
                    }
                }
                StrokeThickness::SidedExpressions(sides) => {
                    let mut touched = false;
                    for slot in [
                        &mut sides.top,
                        &mut sides.right,
                        &mut sides.bottom,
                        &mut sides.left,
                    ] {
                        if let Some(entry) = slot {
                            touched |= replace_thickness_entry(entry);
                        }
                    }
                    if touched {
                        let widths = [&sides.top, &sides.right, &sides.bottom, &sides.left]
                            .into_iter()
                            .map(|entry| match entry {
                                None => Some(None),
                                Some(NumberOrExpression::Number(n)) => Some(Some(*n as f32)),
                                Some(NumberOrExpression::Expression(_)) => None,
                            })
                            .collect::<Option<Vec<Option<f32>>>>();
                        if let Some(widths) = widths {
                            stroke.thickness = StrokeThickness::Sided(SidedThickness {
                                top: widths[0],
                                right: widths[1],
                                bottom: widths[2],
                                left: widths[3],
                            });
                        }
                    }
                }
                _ => {}
            }
            if let Some(fills) = stroke.fill.as_mut() {
                for fill in fills {
                    replace_in_fill(fill, token, new, vars, theme);
                }
            }
        }
    }
    if let Some(effects) = node_effects_opt_mut(node) {
        for effect in effects {
            if let PenEffect::Shadow(body) = effect {
                replace_color(&mut body.color, token, new, vars, theme);
                replace_expr(&mut body.offset_x);
                replace_expr(&mut body.offset_y);
                replace_expr(&mut body.blur);
                replace_expr(&mut body.spread);
            }
        }
    }
    // Text content + styled segment fills.
    if let PenNode::Text(text) = node {
        match &mut text.content {
            TextContent::Plain(content) => {
                if content == token {
                    match new {
                        Some(new) => *content = format!("${new}"),
                        None => {
                            if let Some(VariableScalar::Str(resolved)) =
                                resolve_variable_ref(token, vars, theme)
                            {
                                *content = resolved;
                            }
                        }
                    }
                }
            }
            TextContent::Styled(segments) => {
                for segment in segments {
                    replace_font_family(&mut segment.font_family, token, new, vars, theme);
                    if let Some(fill) = segment.fill.as_mut() {
                        replace_color(fill, token, new, vars, theme);
                    }
                }
            }
        }
        replace_font_family(&mut text.font_family, token, new, vars, theme);
    }
    if let Some(children) = node.children_mut() {
        for child in children {
            replace_in_node(child, token, new, vars, theme);
        }
    }
}

fn replace_in_fill(
    fill: &mut PenFill,
    token: &str,
    new: Option<&str>,
    vars: Option<&Vars>,
    theme: &Theme,
) {
    match fill {
        PenFill::Solid(body) => replace_color(&mut body.color, token, new, vars, theme),
        PenFill::LinearGradient(body) => {
            for stop in &mut body.stops {
                replace_color(&mut stop.color, token, new, vars, theme);
            }
        }
        PenFill::RadialGradient(body) => {
            for stop in &mut body.stops {
                replace_color(&mut stop.color, token, new, vars, theme);
            }
        }
        _ => {}
    }
}

/// Shared mutable access to the `ContainerProps` of the variants
/// that carry one (Frame / Group / Rectangle).
pub(super) fn node_container_mut(
    node: &mut PenNode,
) -> Option<&mut jian_ops_schema::node::container::ContainerProps> {
    match node {
        PenNode::Frame(n) => Some(&mut n.container),
        PenNode::Group(n) => Some(&mut n.container),
        PenNode::Rectangle(n) => Some(&mut n.container),
        _ => None,
    }
}
