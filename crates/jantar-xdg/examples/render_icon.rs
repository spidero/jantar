//! Render an icon file to PNG at a size: `cargo run -p jantar-xdg --example render_icon -- in.svg out.png 256`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, size] = args.as_slice() else {
        eprintln!("usage: render_icon IN OUT SIZE");
        std::process::exit(2);
    };
    let px: u32 = size.parse().expect("size");
    let pm = jantar_xdg::icons::render(std::path::Path::new(input), px).expect("cannot render");
    pm.save_png(output).expect("cannot write");
}
