fn main() -> anyhow::Result<()> {
    trakkin_mappings_cli::main(Some("Print"), &trakkin_mappings_print::SOURCES)
}
