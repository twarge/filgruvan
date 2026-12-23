//! The line to a real server, encrypted as it is in earnest.

mod common;

use common::World;
use filer::{error::Error, server::Server};
use url::Url;

async fn first_word(world: &World) -> filer::error::Result<bool> {
    Server::new(Url::parse(&world.base).unwrap(), None).unwrap().is_there().await
}

/// One test, as what is trusted counts for the whole process.
#[tokio::test(flavor = "multi_thread")]
async fn encrypted_and_only_with_whom_it_should_be() {
    let world = World::with(Some("localhost")).await;
    let other = World::with(Some("files.example.com")).await;
    let refused = |answer| matches!(answer, Err(Error::Offline(why)) if why.contains("certificate"));
    assert!(refused(first_word(&world).await), "nobody vouches for it");

    // Both are trusted now, but one says that it is somebody else.
    let both = world.dir.path().join("trusted.pem");
    let read = |world: &World| std::fs::read_to_string(world.dir.path().join("cert.pem")).unwrap();
    std::fs::write(&both, read(&world) + &read(&other)).unwrap();
    // SAFETY: nothing else in this process reads it at this moment.
    unsafe { std::env::set_var("SSL_CERT_FILE", &both) };
    assert!(refused(first_word(&other).await), "it is another server");
    assert!(first_word(&world).await.unwrap());

    let there = world.elsewhere("Ann").await;
    there.write("there.txt", "from there").await;
    let mut a = world.computer("Ann").await;
    let large: Vec<u8> = (0..9_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    a.sync_well().await;
    a.write("large", &large);
    a.sync_well().await;
    assert_eq!(a.read("there.txt"), "from there");
    let mut b = world.computer("Ann").await;
    b.sync_well().await;
    assert!(std::fs::read(b.at("large")).unwrap() == large);
}
