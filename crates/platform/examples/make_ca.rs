//! Writes a new root certificate and its key into a folder.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: make_ca <folder>")?;
    peekwire_platform::load_or_create_ca(dir.as_ref())?;
    Ok(())
}
