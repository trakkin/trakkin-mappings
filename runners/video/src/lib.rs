use trakkin_mappings_source::registry::SourceDefinition;

pub static SOURCES: [SourceDefinition; 3] = [
    source_anidb::DEFINITION,
    source_anilist::ANIME,
    source_tmdb::DEFINITION,
];
