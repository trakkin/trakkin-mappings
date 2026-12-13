mod commands;
#[cfg(feature = "testing")]
pub mod testing;
pub mod worker;

use trakkin_mappings_source::registry::{Definitions, SourceDefinition};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub fn main(
    runner: Option<&'static str>,
    sources: &'static [SourceDefinition],
) -> anyhow::Result<()> {
    Definitions::new(runner, sources)?.run(commands::run)
}
