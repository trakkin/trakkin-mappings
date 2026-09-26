use utoipa::OpenApi;

use crate::explore;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Trakkin Mappings API",
        description = "Browse catalog entries and mappings."
    ),
    paths(explore::explore, explore::entity, explore::mapping, explore::sources,)
)]
struct Api;

pub fn openapi() -> utoipa::openapi::OpenApi {
    Api::openapi()
}

#[cfg(test)]
mod tests {
    use trakkin_fixtures::assert_openapi;

    #[test]
    fn clients_can_resolve_the_api() {
        assert_openapi(&serde_json::to_value(super::openapi()).unwrap());
    }
}
