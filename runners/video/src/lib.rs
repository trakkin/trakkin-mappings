use trakkin_mappings_source::registry::SourceDefinition;

pub static SOURCES: [SourceDefinition; 2] = [source_anidb::DEFINITION, source_anilist::ANIME];
