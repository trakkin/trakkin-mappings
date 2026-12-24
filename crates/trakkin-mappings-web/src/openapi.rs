use trakkin_mappings_changelog::Change;
use utoipa::OpenApi;

use crate::{
    admin, auth, author, catalog, changelog, entry, mappings, partly_mapped,
    publication::{draft, submissions},
    suggestions,
};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Trakkin Mappings API",
        description = "Browse catalog entries and mappings. Contribution requests use the signed-in session and its CSRF token."
    ),
    paths(
        auth::session,
        admin::admin,
        admin::jobs::jobs,
        admin::jobs::manage,
        catalog::entries,
        catalog::sources,
        entry::entry,
        mappings::mappings,
        changelog::changelog,
        changelog::mappings,
        suggestions::suggestions,
        suggestions::suggestion,
        suggestions::decide,
        partly_mapped::partly_mapped,
        partly_mapped::dismiss,
        author::picker,
        author::compose,
        author::edit,
        author::positions,
        draft::draft,
        draft::change,
        draft::discard,
        draft::preview,
        draft::submit,
        submissions::http::submissions,
        submissions::http::submission,
        submissions::http::update,
    ),
    components(schemas(Change))
)]
struct Api;

pub fn openapi() -> utoipa::openapi::OpenApi {
    Api::openapi()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use trakkin_fixtures::assert_openapi;

    #[test]
    fn clients_can_resolve_the_api_without_access_to_session_secrets() {
        let document = serde_json::to_value(super::openapi()).unwrap();
        assert_openapi(&document);
        let fields = document["components"]["schemas"]["SessionAccount"]["properties"]
            .as_object()
            .unwrap();
        assert_eq!(
            fields.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            [
                "can_administer",
                "can_review",
                "csrf",
                "draft",
                "id",
                "login"
            ]
            .into()
        );
    }
}
