use super::token::fetch_developer_token;
use super::*;
use crate::mock::MockServer;
use vleer_db::models::{Catalog, ItemKind, RemotePlaylist, RemoteSong};

fn ok(body: &str) -> (u16, String) {
    (200, body.to_string())
}

fn missing() -> (u16, String) {
    (
        404,
        r#"{"errors":[{"status":"404","detail":"nothing here"}]}"#.to_string(),
    )
}

#[test]
fn the_developer_token_is_the_one_issued_for_the_web_player() {
    let other = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJPdGhlciJ9.c2ln";
    let wanted = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJBTVBXZWJQbGF5In0.c2ln";
    let server = MockServer::start(move |target| match target {
        "/" => ok(r#"<script type="module" crossorigin src="/assets/index~a1B2c3.js"></script>"#),
        "/assets/index~a1B2c3.js" => ok(&format!(
            r#"const a="eyJnotAToken",b="{other}",c="{wanted}";"#
        )),
        _ => missing(),
    });

    assert_eq!(fetch_developer_token(&server.url).unwrap(), wanted);
}

#[test]
fn library_paging_follows_next_and_adds_catalog_details() {
    let server = MockServer::start(|target| match target {
        "/v1/me/library/songs?limit=100" => ok(r#"{"data":[
            {"id":"i.one","type":"library-songs","attributes":{
                "albumName":"Paper Boats","artistName":"Nia Vale","name":"Harbor",
                "artwork":{"width":1200,"height":1200,"url":"https://img.test/a.jpg/{w}x{h}bb.jpg"},
                "discNumber":1,"durationInMillis":201573,"genreNames":["Pop"],
                "playParams":{"catalogId":"111","id":"i.one","isLibrary":true},
                "releaseDate":"2024-03-20","trackNumber":4}}],
            "next":"/v1/me/library/songs?offset=100","meta":{"total":2}}"#),
        "/v1/me/library/songs?offset=100&limit=100" => ok(r#"{"data":[
            {"id":"i.two","type":"library-songs","attributes":{"name":"Upload"}}],
            "meta":{"total":2}}"#),
        "/v1/me/storefront" => ok(r#"{"data":[{"id":"ch","type":"storefronts"}]}"#),
        "/v1/catalog/ch/songs?ids=111&include=artists" => {
            ok(r#"{"data":[{"id":"111","type":"songs",
            "attributes":{"albumArtistName":"Nia Vale & Band","isrc":"XXAAA2400001",
                "audioTraits":["lossless","lossless-hi-res"],"name":"Harbor"},
            "relationships":{"albums":{"data":[{"id":"222","type":"albums"}]}}}]}"#)
        }
        _ => missing(),
    });
    let seen = std::cell::RefCell::new(Vec::new());

    let songs = server
        .session()
        .all_library_songs(&|ratio, songs| seen.borrow_mut().push((ratio, songs)))
        .unwrap();

    assert_eq!(seen.into_inner(), [(Some(0.5), 1), (Some(1.0), 2)]);
    assert_eq!(
        songs[0],
        RemoteSong {
            id: "i.one".into(),
            title: "Harbor".into(),
            album: Some("Paper Boats".into()),
            album_id: Some("222".into()),
            album_artist: Some("Nia Vale & Band".into()),
            artists: vec!["Nia Vale".into()],
            genres: vec!["Pop".into()],
            track_number: Some(4),
            disc_number: Some(1),
            year: Some(2024),
            duration: 201_573,
            isrc: Some("XXAAA2400001".into()),
            cover_id: Some("https://img.test/a.jpg/600x600bb.jpg".into()),
            format: Some("alac".into()),
            ..Default::default()
        }
    );
    assert_eq!(
        songs[1],
        RemoteSong {
            id: "i.two".into(),
            title: "Upload".into(),
            ..Default::default()
        }
    );
    let requests = server.requests.lock().unwrap();
    for request in requests.iter() {
        let request = request.to_ascii_lowercase();
        assert!(request.contains("authorization: bearer dev-token"));
        assert!(request.contains("media-user-token: music-token"));
        assert!(request.contains("origin: https://music.apple.com"));
    }
}

#[test]
fn a_failed_enrichment_keeps_the_listing() {
    let server = MockServer::start(|target| match target {
        "/v1/me/library/songs?limit=100&offset=0" => ok(r#"{"data":[{"id":"i.one",
            "attributes":{"name":"Harbor","playParams":{"catalogId":"111"}}}],
            "meta":{"total":1}}"#),
        _ => (500, String::new()),
    });

    let page = server.session().library_songs(0, 100).unwrap();

    assert_eq!(page.total, Some(1));
    assert_eq!(page.items[0].title, "Harbor");
    assert_eq!(page.items[0].format, None);
}

#[test]
fn library_playlists_and_their_tracks_are_listed() {
    let server = MockServer::start(|target| match target {
        "/v1/me/library/playlists?limit=100" => ok(r#"{"data":[{"id":"p.mix","attributes":{
            "name":"Morning","canEdit":false,
            "artwork":{"width":null,"height":null,"url":"https://img.test/m.jpg"}}}]}"#),
        "/v1/me/library/playlists/p.mix/tracks?limit=100" => {
            ok(r#"{"data":[{"id":"i.one"},{"id":"i.two"}]}"#)
        }
        _ => missing(),
    });
    let session = server.session();

    let playlists = session.library_playlists().unwrap();
    assert_eq!(
        playlists,
        [RemotePlaylist {
            id: "p.mix".into(),
            name: "Morning".into(),
            owner: None,
            readonly: true,
            cover_id: Some("https://img.test/m.jpg".into()),
            song_count: None,
        }]
    );
    assert_eq!(
        session.library_playlist_tracks("p.mix", "ch").unwrap(),
        ["i.one", "i.two"]
    );
    assert!(session.library_playlist_tracks("../x", "ch").is_err());
}

#[test]
fn search_reads_every_type_and_tolerates_a_missing_one() {
    let server = MockServer::start(|target| {
        assert!(target.starts_with("/v1/catalog/ch/search?term=sea+glass&"));
        ok(r#"{"results":{
            "songs":{"data":[
                {"id":"1","type":"songs","attributes":{"name":"Harbor","artistName":"Nia Vale",
                    "albumName":"Paper Boats","durationInMillis":1000}},
                {"id":"i.two","type":"songs","attributes":{"name":"Mine","artistName":"Nia Vale",
                    "playParams":{"id":"i.two","kind":"song","isLibrary":true}}}]},
            "albums":{"data":[{"id":"2","type":"albums","attributes":{"name":"Paper Boats",
                "artistName":"Nia Vale","trackCount":9,"isSingle":false,
                "editorialNotes":{"short":"Calm."}}}]},
            "playlists":{"data":[{"id":"pl.3","type":"playlists","attributes":{"name":"Shore",
                "curatorName":"Staff","description":{"standard":"Waves."}}}]}
        },"meta":{}}"#)
    });

    let found = server.session().search("ch", "sea glass", 10).unwrap();

    assert_eq!(found.songs.len(), 2);
    assert_eq!(found.songs[0].album_artist, "Nia Vale");
    assert_eq!(
        (found.songs[0].in_library, found.songs[1].in_library),
        (false, true)
    );
    assert_eq!(found.albums[0].track_count, Some(9));
    assert_eq!(found.albums[0].editorial_note.as_deref(), Some("Calm."));
    assert!(found.artists.is_empty());
    assert_eq!(found.playlists[0].description.as_deref(), Some("Waves."));
    assert_eq!(found.playlists[0].track_count, None);
}

#[test]
fn charts_read_the_most_played_arrays() {
    let server = MockServer::start(|_| {
        ok(r#"{"results":{
            "songs":[{"chart":"most-played","data":[{"id":"1","type":"songs","attributes":{"name":"Harbor"}}]}],
            "albums":[{"chart":"most-played","data":[{"id":"2","type":"albums","attributes":{"name":"Paper Boats"}}]}],
            "playlists":[{"chart":"most-played","data":[{"id":"pl.3","type":"playlists","attributes":{"name":"Shore"}}]}]
        }}"#)
    });

    let charts = server.session().charts("ch", 10).unwrap();

    assert_eq!(charts.songs[0].title, "Harbor");
    assert_eq!(charts.albums[0].title, "Paper Boats");
    assert_eq!(charts.playlists[0].name, "Shore");
}

#[test]
fn recommendations_become_shelves_without_group_entries() {
    let server = MockServer::start(|_| {
        ok(r#"{"data":[
            {"id":"g","attributes":{"isGroupRecommendation":true,
                "title":{"stringForDisplay":"Group"}},
             "relationships":{"contents":{"data":[
                {"id":"9","type":"albums","attributes":{"name":"Hidden"}}]}}},
            {"id":"a","attributes":{"isGroupRecommendation":false,
                "title":{"stringForDisplay":"Made for you"}},
             "relationships":{"contents":{"data":[
                {"id":"pl.1","type":"playlists","attributes":{"name":"Shore"}},
                {"id":"2","type":"albums","attributes":{"name":"Paper Boats"}}]}}},
            {"id":"e","attributes":{"title":{"stringForDisplay":"Empty"}},
             "relationships":{"contents":{"data":[{"id":"s","type":"stations"}]}}}
        ]}"#)
    });

    let shelves = server.session().recommendations("ch", 10).unwrap();

    assert_eq!(shelves.len(), 1);
    assert_eq!(shelves[0].title, "Made for you");
    assert_eq!(shelves[0].albums[0].title, "Paper Boats");
    assert_eq!(shelves[0].playlists[0].name, "Shore");
}

#[test]
fn album_tracks_are_paged_and_skip_videos() {
    let server = MockServer::start(|target| match target {
        "/v1/catalog/ch/albums/2/tracks?include=artists&limit=100" => ok(r#"{"data":[
            {"id":"1","type":"songs","attributes":{"name":"Harbor"}},
            {"id":"v","type":"music-videos","attributes":{"name":"Clip"}}],
            "next":"/v1/catalog/ch/albums/2/tracks?offset=2"}"#),
        "/v1/catalog/ch/albums/2/tracks?offset=2&include=artists&limit=100" => {
            ok(r#"{"data":[{"id":"3","type":"songs","attributes":{"name":"Tide"}}]}"#)
        }
        _ => missing(),
    });

    let songs = server.session().album_tracks("ch", "2").unwrap();

    let ids: Vec<&str> = songs.iter().map(|song| song.id.as_str()).collect();
    assert_eq!(ids, ["1", "3"]);
    assert_eq!(songs[1].album_id.as_deref(), Some("2"));
    assert_eq!(server.targets().len(), 2);
}

#[test]
fn rejected_and_missing_requests_have_their_own_errors() {
    let server = MockServer::start(|target| {
        match target {
        "/v1/me/storefront" => (
            401,
            r#"{"errors":[{"status":"401","code":"40100","title":"Unauthorized","detail":"expired"}]}"#
                .to_string(),
        ),
        _ => missing(),
    }
    });
    let session = server.session();

    let signed_out = session.storefront().unwrap_err();
    assert!(matches!(
        signed_out.downcast_ref(),
        Some(AppleError::SignedOut(detail)) if detail == "expired"
    ));
    assert!(!format!("{signed_out:?}").contains("token"));
    let unavailable = session.artist_albums("ch", "5").unwrap_err();
    assert!(matches!(
        unavailable.downcast_ref(),
        Some(AppleError::Unavailable(detail)) if detail == "nothing here"
    ));
}

#[test]
fn artwork_urls_are_square_and_capped_to_the_smaller_side() {
    let art = Artwork {
        width: 1200,
        height: 800,
        template: "https://img.test/{w}x{h}bb.jpg".into(),
    };
    assert_eq!(art.url(600), "https://img.test/600x600bb.jpg");
    assert_eq!(art.url(3000), "https://img.test/800x800bb.jpg");
    assert_eq!(art.url(0), "https://img.test/1x1bb.jpg");
}

#[test]
fn full_size_covers_swap_only_the_size_in_the_file_name() {
    assert_eq!(
        sized_cover("https://img.test/a/b.jpg/600x600bb.jpg", 10_000).as_deref(),
        Some("https://img.test/a/b.jpg/10000x10000bb.jpg")
    );
    assert_eq!(sized_cover("https://img.test/a/cover.jpg", 10_000), None);
    assert_eq!(sized_cover("https://img.test/a/x600bb.jpg", 10_000), None);
}

#[test]
fn covers_must_be_https_images() {
    let session = Session::with_base("http://127.0.0.1:1", "dev", "music");
    assert!(session.cover("http://img.test/a.jpg").is_err());
    assert!(read_image(&b"\x89PNG\r\n"[..]).is_ok());
    assert!(read_image(&b"<html>"[..]).is_err());
    assert!(read_image(&b""[..]).is_err());
}

#[test]
fn shelves_list_recommendations_before_charts() {
    let server = MockServer::start(|target| {
        let album = r#"{"id":"1","type":"albums","attributes":{"name":"Paper Boats",
            "artistName":"Nia Vale","releaseDate":"2024-03-01","artwork":{
            "url":"https://is1-ssl.mzstatic.com/a/{w}x{h}bb.jpg","width":3000,"height":3000}}}"#;
        let body = if target.starts_with("/v1/me/storefront") {
            r#"{"data":[{"id":"de"}]}"#.to_string()
        } else if target.starts_with("/v1/me/recommendations") {
            format!(
                r#"{{"data":[{{"attributes":{{"title":{{"stringForDisplay":""}}}},
                "relationships":{{"contents":{{"data":[{album}]}}}}}}]}}"#
            )
        } else {
            format!(r#"{{"results":{{"albums":[{{"data":[{album}]}}]}}}}"#)
        };
        (200, body)
    });
    let catalog = AppleCatalog::new(Session::with_base(&server.url, "dev", "music"));

    let shelves = catalog.shelves().unwrap();

    let titles: Vec<&str> = shelves.iter().map(|shelf| shelf.title.as_str()).collect();
    assert_eq!(titles, ["Made for You", "Top Albums"]);
    let album = &shelves[0].items[0];
    assert_eq!(album.kind, ItemKind::Album);
    assert_eq!(album.year(), Some("2024"));
    assert_eq!(
        album.artwork.as_deref(),
        Some("https://is1-ssl.mzstatic.com/a/600x600bb.jpg")
    );
}

#[test]
fn the_content_language_follows_the_device_when_the_store_has_it() {
    let store: Vec<String> = ["de-CH", "de-DE", "en-GB", "fr-CH", "it-IT"]
        .map(String::from)
        .to_vec();
    let pick = |wanted: &[&str]| {
        let wanted: Vec<String> = wanted.iter().map(|tag| tag.to_string()).collect();
        crate::pick_language(&wanted, &store)
    };

    assert_eq!(pick(&["de-DE"]).as_deref(), Some("de-DE"));
    assert_eq!(pick(&["de-AT"]).as_deref(), Some("de-CH"));
    assert_eq!(pick(&["en-US"]).as_deref(), Some("en-GB"));
    assert_eq!(pick(&["pt-BR", "it-CH"]).as_deref(), Some("it-IT"));
    assert_eq!(pick(&["pt-BR"]).as_deref(), Some("en-GB"));
    assert_eq!(pick(&[]).as_deref(), Some("en-GB"));
    assert_eq!(crate::pick_language(&[], &["ja".to_string()]), None);
}

#[test]
fn requests_ask_for_that_language_once_the_store_is_known() {
    let mock = MockServer::start(|target| {
        let body = if target.starts_with("/v1/me/storefront") {
            r#"{"data":[{"id":"ch","attributes":{"supportedLanguageTags":["de-CH","en-GB"]}}]}"#
        } else if target.contains("offset=1") {
            r#"{"data":[]}"#
        } else {
            r#"{"data":[],"next":"/v1/me/library/playlists?offset=1&l=en-GB"}"#
        };
        (200, body.to_string())
    });
    let mut session = mock.session();
    session.preferred = vec!["en-US".to_string()];

    session.storefront().unwrap();
    session.library_playlists().unwrap();

    let targets = mock.targets();
    assert!(!targets[0].contains("l=en-GB"));
    assert_eq!(targets.len(), 3);
    for target in &targets[1..] {
        assert_eq!(target.matches("l=en-GB").count(), 1, "{target}");
    }
}

fn sent(server: &MockServer) -> Vec<(String, String)> {
    server
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| {
            let (head, body) = request.split_once("\r\n\r\n").unwrap();
            let mut line = head.split_whitespace();
            let method = line.next().unwrap();
            let target = line.next().unwrap();
            (format!("{method} {target}"), body.to_string())
        })
        .collect()
}

#[test]
fn writes_send_the_documented_method_path_and_body() {
    let server = MockServer::start(|target| match target {
        "/v1/me/library/playlists" => (201, r#"{"data":[{"id":"p.new"}]}"#.to_string()),
        _ => (204, String::new()),
    });
    let session = server.session();
    let songs = vec!["i.one".to_string(), "i.two".to_string()];
    let tracks = serde_json::json!([
        {"id":"i.one","type":"library-songs"},
        {"id":"i.two","type":"library-songs"}
    ]);

    session
        .add_to_library(&["111".to_string(), "222".to_string()])
        .unwrap();
    session.love("i.one").unwrap();
    session.unlove("i.one").unwrap();
    session.rate("i.one", Some(-1)).unwrap();
    session.rate("111", Some(-1)).unwrap();
    session.add_playlist_tracks("p.mix", &songs).unwrap();
    assert_eq!(session.create_playlist("Mine", &songs).unwrap(), "p.new");

    let sent = sent(&server);
    let lines: Vec<&str> = sent.iter().map(|(line, _)| line.as_str()).collect();
    assert_eq!(
        lines,
        [
            "POST /v1/me/library?ids%5Bsongs%5D=111%2C222",
            "PUT /v1/me/ratings/library-songs/i.one",
            "DELETE /v1/me/ratings/library-songs/i.one",
            "PUT /v1/me/ratings/library-songs/i.one",
            "PUT /v1/me/ratings/songs/111",
            "POST /v1/me/library/playlists/p.mix/tracks",
            "POST /v1/me/library/playlists",
        ]
    );
    let json = |body: &str| serde_json::from_str::<serde_json::Value>(body).unwrap();
    assert_eq!(sent[0].1, "");
    assert_eq!(
        json(&sent[1].1),
        serde_json::json!({"type":"rating","attributes":{"value":1}})
    );
    assert_eq!(sent[2].1, "");
    for less in &sent[3..5] {
        assert_eq!(
            json(&less.1),
            serde_json::json!({"type":"rating","attributes":{"value":-1}})
        );
    }
    assert_eq!(json(&sent[5].1), serde_json::json!({"data": tracks}));
    assert_eq!(
        json(&sent[6].1),
        serde_json::json!({
            "attributes":{"name":"Mine"},
            "relationships":{"tracks":{"data": tracks}}
        })
    );
    for request in server.requests.lock().unwrap().iter() {
        let request = request.to_ascii_lowercase();
        assert!(request.contains("authorization: bearer dev-token"));
        assert!(request.contains("media-user-token: music-token"));
        assert!(request.contains("origin: https://music.apple.com"));
    }
}

#[test]
fn writes_refuse_bad_ids_and_report_rejections() {
    let server = MockServer::start(|_| (403, String::new()));
    let session = server.session();

    assert!(session.love("../x").is_err());
    assert!(session.add_to_library(&["1&2".to_string()]).is_err());
    assert!(server.targets().is_empty());
    let refused = session.love("i.one").unwrap_err();
    assert!(matches!(
        refused.downcast_ref(),
        Some(AppleError::SignedOut(_))
    ));
}

#[test]
fn a_saved_song_is_looked_up_again_until_it_appears() {
    let looked = std::sync::atomic::AtomicUsize::new(0);
    let server = MockServer::start(move |target| match target {
        "/v1/me/storefront" => ok(r#"{"data":[{"id":"ch"}]}"#),
        "/v1/me/library?ids%5Bsongs%5D=111" => (202, String::new()),
        "/v1/catalog/ch/songs/111/library" => {
            if looked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                ok(r#"{"data":[]}"#)
            } else {
                ok(r#"{"data":[{"id":"i.one","type":"library-songs"}]}"#)
            }
        }
        "/v1/me/library/songs/i.one" => ok(r#"{"data":[{"id":"i.one",
            "attributes":{"name":"Harbor"}}]}"#),
        "/v1/catalog/ch/songs?ids=111&include=artists" => ok(r#"{"data":[{"id":"111",
            "attributes":{"isrc":"XXAAA2400001"}}]}"#),
        _ => missing(),
    });
    let catalog = AppleCatalog::new(server.session());

    let song = catalog.save_song("111").unwrap();

    assert_eq!(song.id, "i.one");
    assert_eq!(song.isrc.as_deref(), Some("XXAAA2400001"));
    assert_eq!(sent(&server)[1].0, "POST /v1/me/library?ids%5Bsongs%5D=111");
    assert_eq!(server.targets().len(), 6);
}

#[test]
fn a_namesake_without_albums_does_not_stop_the_artist_search() {
    let server = MockServer::start(|target| {
        let path = target.split(['?', '&']).next().unwrap_or_default();
        match path {
            "/v1/me/storefront" => ok(r#"{"data":[{"id":"ch"}]}"#),
            "/v1/catalog/ch/search" => ok(r#"{"results":{"artists":{"data":[
                {"id":"1","type":"artists","attributes":{"name":"Ada"}},
                {"id":"2","type":"artists","attributes":{"name":"Ada"}}]}}}"#),
            "/v1/catalog/ch/artists/2/albums" => ok(r#"{"data":[
                {"id":"9","type":"albums","attributes":{"name":"Owned"}}]}"#),
            _ => missing(),
        }
    });
    let found = AppleCatalog::new(server.session())
        .find_artist("Ada", &[], &["Owned".to_string()])
        .unwrap();
    assert_eq!(found.unwrap().id, "2");
}

#[test]
fn an_uploaded_song_comes_with_the_address_of_its_file() {
    let server = MockServer::start(|target| match target {
        "/WebObjects/MZPlay.woa/wa/webPlayback" => {
            ok(r#"{"songList":[{"assets":[{"URL":"https://files.example/audio"}]}]}"#)
        }
        _ => missing(),
    });
    let url = server.session().uploaded_asset("i.abc").unwrap();
    assert_eq!(url, "https://files.example/audio");
    let requests = server.requests.lock().unwrap();
    assert!(requests[0].starts_with("POST "));
    let body = &requests[0][requests[0].find('{').unwrap()..];
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["universalLibraryId"], "i.abc");
    assert_eq!(body["isLibrary"], true);
}

#[test]
fn stations_are_listed_and_hand_out_their_next_songs() {
    let server = MockServer::start(|target| {
        let body = if target.starts_with("/v1/me/storefront") {
            r#"{"data":[{"id":"de"}]}"#
        } else if target.starts_with("/v1/me/recommendations") {
            r#"{"data":[{"attributes":{"title":{"stringForDisplay":"Stations for You"}},
                "relationships":{"contents":{"data":[{"id":"ra.q-1","type":"stations",
                "attributes":{"name":"Discovery"}}]}}}]}"#
        } else if target.starts_with("/v1/me/stations/next-tracks/ra.q-1?") {
            r#"{"data":[{"id":"7","type":"songs","attributes":{"name":"First Sun"}}]}"#
        } else {
            return missing();
        };
        ok(body)
    });
    let catalog = AppleCatalog::new(Session::with_base(&server.url, "dev", "music"));

    let station = catalog.shelves().unwrap()[0].items[0].clone();
    assert!(station.is_station());
    let songs = catalog.tracks(station.kind, &station.id).unwrap();

    let titles: Vec<&str> = songs.iter().map(|song| song.title.as_str()).collect();
    assert_eq!(titles, ["First Sun"]);
}
