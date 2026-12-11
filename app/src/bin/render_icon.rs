//! Renders an SVG to a square PNG of a given size: `render-icon <in.svg> <out.png> <size>`.
//! The install scripts make the app icon's images from `app/icon/` with it, so no PNG is kept.

use resvg::{tiny_skia, usvg};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [svg, png, size] = args.as_slice() else {
        return Err("usage: render-icon <in.svg> <out.png> <size>".into());
    };
    let size: u32 = size.parse()?;
    let tree = usvg::Tree::from_data(&std::fs::read(svg)?, &usvg::Options::default())?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or("size is zero")?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(png)?;
    Ok(())
}
