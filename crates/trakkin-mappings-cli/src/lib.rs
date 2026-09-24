mod commands;
#[cfg(feature = "testing")]
pub mod testing;

use trakkin_mappings_source::registry::{Definitions, SourceDefinition};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub fn main(sources: &'static [SourceDefinition]) -> anyhow::Result<()> {
    Definitions::new(sources)?.run(commands::run)
}
