fn main() -> anyhow::Result<()> {
    trakkin_mappings_cli::main(Some("Video"), &trakkin_mappings_video::SOURCES)
}
