use std::io;

fn main() -> io::Result<()> {
    trakkin_web::export_openapi(&trakkin_mappings_web::openapi())?;
    Ok(())
}
