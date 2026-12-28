//! The capture screen against its model, with input that shrinks as one case.

#[allow(dead_code, reason = "the served test is `src/main.rs`'s")]
#[path = "../src/capture.rs"]
mod model;

use enquadre_core::capture::*;
use model::*;
use tear_pbt::prelude::*;

type Coins = (bool, bool, bool, bool);

fn side(long: std::ops::RangeInclusive<i32>) -> Gen<i32> {
    gens::frequency([(4, gens::i32_range(long)), (1, gens::i32_range(1..=12))])
}

fn rect_near(width: i32, height: i32) -> Gen<Rect> {
    let corner = |size: i32| gens::i32_range(-20..=size + 20);
    let near = gens::tuple((corner(width), corner(height), corner(width), corner(height)))
        .map(|(a, b, c, d)| Rect::new(a.min(c), b.min(d), a.max(c), b.max(d)));
    let wild = || gens::i32_range(i32::MIN..=i32::MAX);
    let wild = gens::tuple((wild(), wild(), wild(), wild())).map(|(a, b, c, d)| Rect::new(a, b, c, d));
    gens::frequency([(9, near), (1, wild)])
}

fn scale() -> Gen<f32> {
    let usual = gens::constant_from([1., 1.25, 1.5, 2., 0.5, 3.]);
    gens::frequency([(19, usual), (1, gens::one_of([gens::f32_range(-1e9..=1e9), gens::constant_from([f32::NAN, f32::INFINITY])])), (1, gens::f32_range(0.4..=4.))])
}

fn monitors(width: i32, height: i32) -> Gen<Vec<Monitor>> {
    let any = gens::tuple((rect_near(width, height), rect_near(width, height), scale()))
        .map(|(area, work, scale)| Monitor { area, work, scale });
    // Two displays side by side with a task bar each.
    let pair = gens::tuple((gens::i32_range(1..=width), scale(), scale(), gens::i32_range(0..=30))).map(move |(x, a, b, bar)| {
        let display = |left, right, scale| {
            let area = Rect::new(left, 0, right, height);
            Monitor { area, work: Rect { bottom: height - bar, ..area }, scale }
        };
        vec![display(0, x, a), display(x, width, b)]
    });
    gens::frequency([(2, pair), (1, gens::vec(any, 0..=3))])
}

fn shot() -> Gen<Shot> {
    gens::tuple((side(60..=420), side(40..=280))).flat_map(|(width, height)| {
        let targets = gens::vec(rect_near(width, height), 0..=4);
        let rest = (monitors(width, height), targets, gens::bool(), gens::option(rect_near(width, height)), gens::u8_range(0..=255));
        gens::tuple(rest).map(move |(monitors, mut targets, whole, last, salt)| {
            if whole {
                targets.push(Rect::new(0, 0, width, height));
            }
            Shot { output: Output { width, height, monitors, targets, last }, salt }
        })
    })
}

fn setup() -> Gen<Setup> {
    let coins = || gens::tuple((gens::bool(), gens::bool(), gens::bool(), gens::bool()));
    let shots = gens::frequency([(3, gens::vec(shot(), 1)), (2, gens::vec(shot(), 2..=3))]);
    gens::tuple((coins(), coins(), gens::bool(), shots)).map(|((snap, loupe, guides, labels), rest, mac_keys, shots)| {
        let (instant, last_pixel_is_edge, click_output, light_dim): Coins = rest;
        let options = Options {
            toggles: Toggles { snap, loupe, guides },
            buttons: if labels { Buttons::Labeled } else { Buttons::IconOnly },
            instant,
            last_pixel_is_edge,
            click_output,
            light_dim,
            mac_keys,
        };
        Setup { options, shots }
    })
}

fn spot() -> Gen<Spot> {
    let at = |low, high| gens::tuple((gens::i32_range(low..=high), gens::i32_range(low..=high)));
    let edge = gens::tuple((gens::u8_range(0..=3), gens::u8_range(0..=3)));
    gens::frequency([
        (4, at(-10, 430).map(|(x, y)| Spot::At { x, y })),
        (4, at(-14, 14).map(|(x, y)| Spot::By { x, y })),
        (2, edge.map(|(x, y)| Spot::Edge { x, y })),
        (2, gens::u8_range(0..=4).map(|n| Spot::Target { n })),
        (4, gens::u8_range(0..=2).map(|n| Spot::Button { n })),
        (1, gens::constant(Spot::Rim)),
        (1, at(i32::MIN, i32::MAX).map(|(x, y)| Spot::At { x, y })),
    ])
}

fn press(key: Gen<String>) -> Gen<KeyPress> {
    let held = || gens::bool_with_prob(0.2);
    gens::tuple((key, held(), held(), held(), held())).map(|(key, shift, ctrl, alt, logo)| KeyPress { key, shift, ctrl, alt, logo })
}

fn events() -> Gen<Vec<Event>> {
    let pointer = |kind: Kind| {
        let away = gens::frequency([(5, gens::constant(0)), (1, gens::u8_range(1..=3))]);
        gens::tuple((spot(), away)).map(move |(spot, away)| Event::Pointer { kind, spot, away })
    };
    let keys = [
        "Left", "Right", "Up", "Down", "Tab", "Space", "Enter", "Escape", " ", "m", "W", "g", "r", "C", "c", "s", "e", "x", "", "é", "cc",
    ];
    let key = gens::frequency([(9, gens::constant_from(keys).map(str::to_owned)), (1, gens::string().max_len(3))]);
    let known = [0xFF1B, 0xFF0D, 0xFF8D, 0x20, 0xFF09, 0xFE20, 0xFF51, 0xFF52, 0xFF53, 0xFF54, 0x72, 0x43, 0x73, 0x67, 0x6d, 0x77];
    let sym = gens::frequency([(4, gens::constant_from(known)), (1, gens::u32_range(0..=u32::MAX))]);
    let one = |event| gens::constant(vec![event]);
    let step = gens::frequency([
        // Whole gestures, so that most cases get past the first press.
        (4, gens::tuple((pointer(Kind::Down), pointer(Kind::Move), pointer(Kind::Up))).map(|(a, b, c)| vec![a, b, c])),
        (2, gens::u8_range(0..=2).map(|n| {
            [Kind::Move, Kind::Down, Kind::Up].map(|kind| Event::Pointer { kind, spot: Spot::Button { n }, away: 0 }).to_vec()
        })),
        (2, gens::tuple((pointer(Kind::Down), pointer(Kind::Move), pointer(Kind::Move), pointer(Kind::Move))).map(|(a, b, c, d)| {
            let space = Event::Key { press: KeyPress { key: "Space".to_owned(), ..Default::default() } };
            vec![a, b, space, c, Event::SpaceUp, d]
        })),
        (2, pointer(Kind::Down).map(|e| vec![e])),
        (4, pointer(Kind::Move).map(|e| vec![e])),
        (2, pointer(Kind::Up).map(|e| vec![e])),
        (1, pointer(Kind::RightDown).map(|e| vec![e])),
        (1, pointer(Kind::RightUp).map(|e| vec![e])),
        (6, press(key).map(|press| vec![Event::Key { press }])),
        (2, gens::tuple((sym, press(gens::constant(String::new())))).map(|(sym, held)| vec![Event::Keysym { sym, held }])),
        (1, one(Event::SpaceUp)),
        (1, one(Event::Lost)),
        (1, gens::bool().map(|shown| vec![Event::Prompt { shown }])),
        (1, one(Event::Warm)),
    ]);
    gens::vec(step, 3..=16).map(|steps| steps.concat())
}

#[tear_pbt::test(runs = 60)]
fn the_screen_follows_its_model() {
    property((setup(), events()), |cx, (setup, events)| {
        let mut screen = Screen::new(&setup, false).unwrap_or_else(|why| panic!("{why}"));
        for event in &events {
            if let Err(why) = screen.step(event) {
                panic!("{why}");
            }
        }
        screen.seen.iter().for_each(|label| cx.collect(*label));
    })
    .check();
}
