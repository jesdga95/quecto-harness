use super::*;

/// Each protocol sends the sampling fields it lists and no other.
#[tokio::test]
async fn protocols_send_the_sampling_they_list() {
    let req = ChatRequest {
        temperature: Some(0.5),
        top_p: Some(0.9),
        top_k: Some(40),
        repeat_penalty: Some(1.1),
        seed: Some(7),
        ..ask("hi")
    };
    use crate::sampling::*;
    let names: Vec<&str> = protocols().iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        ["llamacpp", "basalt", "chat", "responses", "anthropic"]
    );
    for spec in protocols() {
        let server = Server::start(|_| Answer::new(500, "{}")).await;
        chat(&client(&server, spec.name), &req).await.2.unwrap_err();
        let body = parsed(&server.last().body);
        for field in [TEMPERATURE, TOP_P, TOP_K, REPEAT_PENALTY, SEED] {
            assert_eq!(
                body.get(field).is_some(),
                spec.sampling.contains(&field),
                "{} {field}",
                spec.name
            );
        }
    }
}
