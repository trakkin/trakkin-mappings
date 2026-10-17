use trakkin_mappings_source::registry::SourceDefinition;

pub static SOURCES: [SourceDefinition; 5] = [
    source_anidb::DEFINITION,
    source_anilist::ANIME,
    source_myanimelist::ANIME,
    source_tmdb::DEFINITION,
    source_tvdb::DEFINITION,
];
