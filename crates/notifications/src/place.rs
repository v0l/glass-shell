use glass_shell::config::Position;
use glass_shell::theme::EDGE_GAP;
use glasswork::layer_run::{Anchor, KeyboardInteractivity, Layer, LayerOptions, Margins};

pub fn layer(position: Position, width: u32, height: u32) -> LayerOptions {
    LayerOptions {
        layer: Layer::Overlay,
        anchor: anchor(position),
        size: (width, height),
        margins: margins(position),
        keyboard: KeyboardInteractivity::None,
        ..LayerOptions::default()
    }
}

pub fn anchor(position: Position) -> Anchor {
    match position {
        Position::TopRight => Anchor::TOP | Anchor::RIGHT,
        Position::TopLeft => Anchor::TOP | Anchor::LEFT,
        Position::TopCenter => Anchor::TOP,
        Position::BottomRight => Anchor::BOTTOM | Anchor::RIGHT,
        Position::BottomLeft => Anchor::BOTTOM | Anchor::LEFT,
        Position::BottomCenter => Anchor::BOTTOM,
    }
}

pub fn margins(position: Position) -> Margins {
    let anchored = anchor(position);
    let gap = |edge| {
        if anchored.contains(edge) { EDGE_GAP } else { 0 }
    };
    Margins {
        top: gap(Anchor::TOP),
        right: gap(Anchor::RIGHT),
        bottom: gap(Anchor::BOTTOM),
        left: gap(Anchor::LEFT),
    }
}

pub fn height_limit(position: Position, output_height: u32, bleed: Margins) -> u32 {
    let far = if position.at_bottom() {
        bleed.top
    } else {
        bleed.bottom
    };
    output_height.saturating_sub(2 * EDGE_GAP.unsigned_abs() + far.unsigned_abs())
}
