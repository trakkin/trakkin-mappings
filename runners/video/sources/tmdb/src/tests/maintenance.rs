use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, AcquisitionRequest, Source, TaskDescriptor, TaskRequest,
    testing::{reply, server},
};

use crate::Tmdb;

fn show() -> Value {
    json!({"id":1,"name":"Updated","number_of_seasons":2,"number_of_episodes":2,"seasons":[
        {"id":10,"season_number":1,"episode_count":1,"name":"First","vote_average":7.0},
        {"id":20,"season_number":2,"episode_count":1,"name":"Second","vote_average":8.0}
    ],"external_ids":{"tvdb_id":42},"alternative_titles":{"results":[{"title":"Alternate"}]},
    "translations":{"translations":[{"iso_639_1":"ja","data":{"name":"Translated"}}]}})
}

fn request(key: &str, stage: Option<Value>) -> AcquisitionRequest {
    AcquisitionRequest::new(
        "tv:1",
        TaskRequest {
            key: key.into(),
            descriptor: TaskDescriptor {
                stage,
                parent: (key != "tv:1").then(|| "tv:1".into()),
                ..TaskDescriptor::default()
            },
        },
    )
}

fn acquire(provider: &mut Tmdb, request: AcquisitionRequest) -> Acquired {
    provider.acquire(&[request]).unwrap().remove(0).unwrap()
}

#[test]
fn full_show_acquisition_plans_every_listed_season() {
    let (endpoint, handle) = server(vec![reply(
        "append_to_response=external_ids%2Calternative_titles%2Ctranslations",
        show(),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, &endpoint, &endpoint)
            .unwrap();
    let piece = acquire(&mut provider, request("tv:1", None));
    handle.join().unwrap();
    assert!(piece.reconcile);
    assert_eq!(
        piece
            .tasks
            .iter()
            .map(|task| task.key.as_str())
            .collect::<Vec<_>>(),
        ["season:10", "season:20"]
    );
}

#[test]
fn rejects_invalid_durable_stages_and_parts() {
    let endpoint = "http://127.0.0.1:1";
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["tv"], endpoint, endpoint).unwrap();
    for stage in [
        Value::Null,
        json!({"stage":"order"}),
        json!({"stage":"season","show":1,"number":1,"id":10,"typo":null}),
    ] {
        let result = provider
            .acquire(&[request("tv:1", Some(stage))])
            .unwrap()
            .remove(0);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Invalid TMDB task stage")
        );
    }
    let piece = Acquired {
        part: Some(json!({"kind":"series","record":{"id":1}})),
        ..Acquired::default()
    };
    assert!(
        provider
            .assemble("tv:1", &[piece], &mut Default::default())
            .unwrap_err()
            .to_string()
            .contains("Invalid TMDB acquisition part")
    );
    assert_eq!(provider.request_counter().unwrap().used(), 0);
}
