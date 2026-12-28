//! Items stated in the attributes of a page (microdata) read as its JSON-LD does.

mod common;

use common::*;
use pageon::{Budget, Dump, LoadOptions, Mode, Read, Replay, Session};
use serde_json::{Value, json};

const URL: &str = "https://shop.test/en/shoe";

/// The header of the agent view and the data view of a page.
fn read(body: &str) -> (String, Value) {
    let session = Session::new(Replay::new(site(vec![html(URL, body)])));
    let mut tab = session
        .open(URL, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let header = tab.observe().lines().next().unwrap_or("").to_string();
    let data = tab.view(Dump::Data, Budget::o200k(100_000));
    let data = serde_json::from_str(&data).unwrap_or_else(|e| panic!("{e}: {data}"));
    (header, data)
}

const SHOE: &str = "<div itemscope itemtype='https://schema.org/Product' itemid='#shoe'>\
    <h1 itemprop=name>Trail\n <b>shoe</b></h1>\
    <img itemprop=image src=/a.png><img itemprop=image src=b.png>\
    <img itemprop=image src='data:image/gif;base64,R0lGOD'>\
    <div itemprop=offers itemscope itemtype='http://schema.org/Offer'>\
      <span itemprop=price content=1299.00>€1,299</span><meta itemprop=priceCurrency content=EUR>\
      <link itemprop=availability href='https://schema.org/InStock'></div>\
    <time itemprop=releaseDate datetime=2026-12-01>1 December</time>\
    <data itemprop='sku mpn' value=TS-1>Model 1</data></div>";

#[test]
fn a_product_reads_as_json_ld_does() {
    let (header, v) = read(SHOE);
    assert!(header.contains(" data:Product"), "{header}");
    assert_eq!(
        v["structured"],
        json!([{
            "@type": "Product", "@id": "https://shop.test/en/shoe#shoe",
            "name": "Trail shoe",
            "image": ["https://shop.test/a.png", "https://shop.test/en/b.png"],
            "offers": {"@type": "Offer", "price": "1299.00", "priceCurrency": "EUR",
                       "availability": "https://schema.org/InStock"},
            "releaseDate": "2026-12-01", "sku": "TS-1", "mpn": "TS-1",
        }])
    );
    assert!(v.get("prices_not_shown").is_none(), "{v}");
}

#[test]
fn what_json_ld_states_too_is_there_once() {
    let ld = |more: &str| {
        format!(
            "<script type=application/ld+json>{{\"@graph\":[{{\"@type\":\"http://schema.org/Product\",\
             \"name\":\"Shoe\",\"sku\":\"1\"{more}}}]}}</script>\
             <div itemscope itemtype=https://schema.org/Product><p itemprop=name>Shoe</p>\
             <p itemprop=color>Red</p></div>"
        )
    };
    let (_, v) = read(&ld(",\"color\":\"red\""));
    assert_eq!(v["structured"].as_array().map(Vec::len), Some(1), "{v}");
    // One that says more stays.
    let (_, v) = read(&ld(""));
    assert_eq!(v["structured"][1]["color"], "Red", "{v}");
}

#[test]
fn a_stated_price_that_nobody_sees_is_told() {
    let (_, v) = read(
        "<div itemscope itemtype=https://schema.org/Offer>\
         <meta itemprop=price content=999><p>Now 1,299 €</p></div>",
    );
    assert_eq!(v["prices_not_shown"], json!([999]), "{v}");
}

#[test]
fn parts_of_the_page_are_left_out_and_not_what_they_hold() {
    let long = "word ".repeat(200);
    let (header, v) = read(&format!(
        "<body itemscope itemtype=https://schema.org/WebPage>\
         <header itemscope itemtype=https://schema.org/WPHeader><p itemprop=headline>Shop</p>\
         <div itemprop=publisher itemscope itemtype=https://schema.org/Organization>\
         <b itemprop=name>Shop Inc</b></div></header>\
         <article itemscope itemtype='https://schema.org/Article https://data.test/Post'>\
         <div itemprop=text><script>let x</script><p>One</p><p>{long}</p></div></article>\
         <p itemscope><i itemprop=note>Plain</i></p></body>"
    ));
    assert!(header.contains(" data:Article"), "{header}");
    let all = &v["structured"];
    assert_eq!(all[0], json!({"@type": "Organization", "name": "Shop Inc"}));
    assert_eq!(
        all[1]["@type"],
        json!(["Article", "https://data.test/Post"])
    );
    let text = all[1]["text"].as_str().unwrap_or("");
    assert!(text.starts_with("One word word"), "{text}");
    assert_eq!(text.chars().count(), 300);
    assert_eq!(all[2], json!({"note": "Plain"}));
    assert_eq!(all.as_array().map(Vec::len), Some(3), "{v}");
}

#[test]
fn itemref_joins_what_stands_elsewhere() {
    let (_, v) = read(
        "<p id=a itemprop=name>First</p><div id=c><p itemprop=name>Third</p></div>\
         <div itemscope itemref='c a a missing' itemtype=https://schema.org/Thing>\
         <p itemprop=name>Own</p></div>",
    );
    assert_eq!(v["structured"][0]["name"], json!(["First", "Third", "Own"]));
}

#[test]
fn items_that_name_one_another_end() {
    // One inside itself, two in a circle, and a tower in which each names the next twice.
    let mut page = String::from(
        "<div itemscope itemref=s><p itemprop=name>Self</p></div>\
         <div id=s itemprop=again itemscope itemref=s><p itemprop=name>S</p></div>\
         <div itemscope itemref=x></div>\
         <div id=x itemprop=y itemscope itemref=y><p itemprop=name>X</p></div>\
         <div id=y itemprop=x itemscope itemref=x><p itemprop=name>Y</p></div>\
         <div itemscope itemref='a0 b0'></div>",
    );
    for i in 0..20 {
        for side in ["a", "b"] {
            let next = i + 1;
            page += &format!(
                "<div id={side}{i} itemprop='{side} p{i} q{i}' itemscope \
                 itemref='a{next} b{next}'><p itemprop=name>N</p></div>"
            );
        }
    }
    // Many items that each name the same long part.
    page += "<div id=part>";
    page += &"<p itemprop=t>text</p>".repeat(3_000);
    page += "</div>";
    page += &"<div itemscope itemref=part></div>".repeat(3_000);
    let (_, v) = read(&page);
    let x = &v["structured"][1]["y"];
    assert_eq!(x["x"], json!({"name": "Y"}), "{x}");
    assert_eq!(v["structured"][0]["again"], json!({"name": "S"}));
}

#[test]
fn a_typed_secret_is_not_shown_in_an_item() {
    let log = site(vec![html(
        URL,
        "<input aria-label=Key oninput=\"document.querySelector('[itemprop]').content=this.value\">\
         <div itemscope><meta itemprop=name content=none></div>",
    )]);
    let env = pageon::Secrets::new(Replay::new(log)).with(
        "key",
        pageon::Secret::value("SECRET_23_VALUE").origins(["https://shop.test"]),
    );
    let s = Session::new(&env);
    let mut tab = s
        .open(URL, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let field = find(&tab.observe(), "textbox", "Key");
    tab.act(pageon::Action::Type(field, "secret://key".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    let budget = Budget::o200k(4000);
    let data = tab
        .read(&Read::Data { budget })
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!data.contains("SECRET_23"), "{data}");
    assert!(data.contains(r#""name":"secret://key""#), "{data}");
}
