//! Prints a PDF's blocks: `cargo run -p pageon-pdf --example read -- FILE.pdf`.

fn main() {
    let path = std::env::args().nth(1).expect("usage: read FILE.pdf");
    let bytes = std::fs::read(&path).expect("readable file");
    match pageon_pdf::read(&bytes, &pageon_pdf::Limits::default()) {
        Ok(doc) => {
            println!(
                "title: {:?} pages: {} tagged: {}",
                doc.title, doc.total_pages, doc.tagged
            );
            for (i, p) in doc.pages.iter().enumerate() {
                println!("--- page {} {:?}", i + 1, p.cut);
                for b in &p.blocks {
                    let kind = match b {
                        pageon_pdf::Block::Heading(n, _) => format!("H{n}"),
                        pageon_pdf::Block::Paragraph(_) => "P".into(),
                        pageon_pdf::Block::Item(_) => "LI".into(),
                        pageon_pdf::Block::Table(_) => "TABLE".into(),
                        pageon_pdf::Block::Figure(_) => "FIG".into(),
                        pageon_pdf::Block::Hidden(_) => "HIDDEN".into(),
                    };
                    println!("[{kind}] {}", b.text());
                }
                for f in &p.furniture {
                    println!("[FURN] {}", pageon_pdf::plain(f));
                }
            }
        }
        Err(e) => println!("error: {e}"),
    }
}
