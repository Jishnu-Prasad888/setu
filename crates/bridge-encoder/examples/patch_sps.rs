//! Dev tool: apply the host's SPS "no reordering" patch to an Annex-B file.
//! `cargo run -p bridge-encoder --example patch_sps -- in.h264 out.h264`
use bridge_encoder::{annexb, sps};

fn main() -> std::io::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let [_, inp, out] = a.as_slice() else {
        eprintln!("usage: patch_sps <in.h264> <out.h264>");
        std::process::exit(2);
    };
    let data = std::fs::read(inp)?;
    let (mut buf, mut n) = (Vec::new(), 0);
    for au in annexb::split_access_units(&data) {
        match sps::ensure_no_reorder(&au) {
            Some(p) => {
                n += 1;
                buf.extend(p)
            }
            None => buf.extend(au),
        }
    }
    std::fs::write(out, buf)?;
    eprintln!("patched {n} access unit(s)");
    Ok(())
}
