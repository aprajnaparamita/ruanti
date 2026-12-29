mod common;

use std::time::Duration;

use common::{AWFUL, CLIENT_ID, Client, LinkQuality, PERFECT, Rng, World, ms};
use ruanti_net::transport::{CloseReason, Connection, DatagramError, Event, SendError};

impl Client for Connection {
    type Event = Event;

    fn receive(&mut self, now: Duration, datagram: &[u8]) {
        self.receive_datagram(now, datagram)
            .expect("the server double sends nothing invalid");
    }

    fn poll(&mut self, now: Duration) -> (Vec<Event>, Vec<Vec<u8>>, Option<Duration>) {
        let output = Connection::poll(self, now);
        (output.events, output.datagrams, output.next_deadline)
    }
}

const START: Duration = ms(123_456_789);

fn world(quality: LinkQuality, seed: u64) -> World<Connection> {
    World::new(Connection::new(START), START, quality, seed)
}

fn messages(events: &[Event]) -> Vec<&[u8]> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Message(m) => Some(&m[..]),
            _ => None,
        })
        .collect()
}

/// A datagram from the server on channel 0.
fn from_server(body: &[u8]) -> Vec<u8> {
    [&[0x4f, 0x45, 0x74, 0x03, 0, 1, 0], body].concat()
}

#[test]
fn opens_like_the_reference() {
    let mut c = Connection::new(START);
    let first = c.poll(START);
    let hello = [0x4f, 0x45, 0x74, 0x03, 0, 0, 0, 3, 0xff, 0xdc, 1, 0, 0];
    assert_eq!(first.datagrams, [hello]);

    // SET_PEER_ID, itself reliable: acknowledged, and used from then on, also by resends.
    c.receive_datagram(
        START + ms(30),
        &from_server(&[3, 0xff, 0xdc, 0, 1, 0x12, 0x34]),
    )
    .unwrap();
    let second = c.poll(START + ms(30));
    assert_eq!(second.events, [Event::PeerIdAssigned(0x1234)]);
    assert_eq!(
        second.datagrams,
        [[0x4f, 0x45, 0x74, 0x03, 0x12, 0x34, 0, 0, 0, 0xff, 0xdc]]
    );
    let third = c.poll(START + ms(500));
    let resent = [
        0x4f, 0x45, 0x74, 0x03, 0x12, 0x34, 0, 3, 0xff, 0xdc, 1, 0, 0,
    ];
    assert_eq!(third.datagrams, [resent]);
}

#[test]
fn resends_wait_longer_each_time() {
    let mut c = Connection::new(START);
    let mut deadline = c.poll(START).next_deadline.unwrap();
    let mut waits = Vec::new();
    let mut last = START;
    while waits.len() < 4 {
        let output = c.poll(deadline);
        assert_eq!(output.datagrams.len(), 1);
        waits.push((deadline - last).as_millis());
        last = deadline;
        deadline = output.next_deadline.unwrap();
    }
    // 0.5 s times 1.5 to the power of the number of resends so far
    assert_eq!(waits, [500, 750, 1125, 1687]);
}

#[test]
fn every_message_arrives_once_and_in_order_over_an_awful_link() {
    for seed in 0..5 {
        let mut w = world(AWFUL, seed);
        let mut rng = Rng(seed + 100);
        let mut up: [Vec<Vec<u8>>; 3] = Default::default();
        let mut down: [Vec<Vec<u8>>; 3] = Default::default();
        for i in 0..600u32 {
            let channel = rng.below(3) as u8;
            // Around the limits of one packet, and now and then many packets.
            let len = [4, 100, 494, 495, 496, 501, 502, 503, 2000, 20_000][rng.below(10) as usize];
            let mut message = rng.bytes(len);
            message[0] = channel;
            message[1..4].copy_from_slice(&i.to_be_bytes()[1..]);
            if rng.below(2) == 0 {
                w.client
                    .send(w.now, channel, true, message.clone())
                    .unwrap();
                up[usize::from(channel)].push(message);
            } else {
                w.server.send(channel, true, &message);
                down[usize::from(channel)].push(message);
            }
        }
        let expected_down: usize = down.iter().map(Vec::len).sum();
        let expected_up: usize = up.iter().map(Vec::len).sum::<usize>() + 1;
        w.run_until(ms(600_000), |w| {
            messages(&w.events).len() == expected_down
                && w.server.received.len() == expected_up
                && w.server.is_idle()
        });
        w.run_for(ms(3000));

        for channel in 0..3u8 {
            let mut got: Vec<&[u8]> = messages(&w.events);
            got.retain(|m| m[0] == channel);
            assert!(
                got == down[usize::from(channel)],
                "seed {seed}, down {channel}"
            );
            let mut got = w
                .server
                .received
                .iter()
                .filter(|(c, _)| *c == channel)
                .map(|(_, m)| m);
            if channel == 0 {
                assert_eq!(got.next(), Some(&vec![0, 0]), "the opening packet");
            }
            assert!(
                got.eq(&up[usize::from(channel)]),
                "seed {seed}, up {channel}"
            );
        }
        let stats = w.client.stats();
        assert!(stats.resends > 0);
        // The mean of the simulated round trips is 100 ms.
        assert!((ms(60)..ms(180)).contains(&stats.rtt.unwrap()), "{stats:?}");
    }
}

#[test]
fn resend_timeout_follows_a_link_that_becomes_slow() {
    let steady = |delay| LinkQuality {
        min_delay: delay,
        max_delay: delay,
        ..PERFECT
    };
    let mut w = world(steady(15), 0);
    let mut exchange = |delay| {
        w.set_quality(steady(delay));
        for i in 0..100u8 {
            w.client.send(w.now, 0, true, vec![0, i]).unwrap();
            w.run_for(ms(100));
        }
        w.run_for(ms(2000));
        let before = w.client.stats();
        w.client.send(w.now, 0, true, vec![0, 0]).unwrap();
        w.run_for(ms(2000));
        assert_eq!(w.client.stats().resends, before.resends, "{before:?}");
        before.rtt.unwrap()
    };
    assert!((ms(29)..ms(31)).contains(&exchange(15)));
    assert!((ms(600)..ms(801)).contains(&exchange(400)));
}

#[test]
fn megabytes_in_one_message_both_ways() {
    let quality = LinkQuality {
        loss: 3,
        duplication: 3,
        min_delay: 10,
        max_delay: 30,
    };
    let mut w = world(quality, 7);
    let up = Rng(1).bytes(2_500_000);
    let down = Rng(2).bytes(6_000_000);
    w.client.send(w.now, 1, true, up.clone()).unwrap();
    w.server.send(2, true, &down);
    w.run_until(ms(300_000), |w| {
        w.server.received.len() == 2 && !messages(&w.events).is_empty()
    });
    assert!(messages(&w.events) == [&down[..]]);
    assert!(w.server.received.contains(&(1, up)));
}

#[test]
fn sequence_numbers_wrap_around_more_than_once() {
    // Twice around the 65536 numbers, with enough trouble to have old and early packets there.
    const COUNT: u32 = 140_000;
    let quality = LinkQuality {
        loss: 1,
        duplication: 1,
        min_delay: 5,
        max_delay: 15,
    };
    let mut w = world(quality, 3);
    for i in 0..COUNT {
        w.client
            .send(w.now, 0, true, i.to_be_bytes().to_vec())
            .unwrap();
        w.server.send(0, true, &i.to_be_bytes());
    }
    let mut received = 0;
    w.run_until(ms(3_000_000), |w| {
        for event in w.events.drain(..) {
            if let Event::Message(m) = event {
                assert_eq!(m, u32::to_be_bytes(received));
                received += 1;
            }
        }
        received == COUNT && w.server.received.len() == COUNT as usize + 1
    });
    let numbers = w.server.received[1..].iter().map(|(_, m)| &m[..]);
    assert!(numbers.eq((0..COUNT).map(u32::to_be_bytes).collect::<Vec<_>>()));
}

#[test]
fn unreliable_messages_are_split_but_not_repeated() {
    let mut w = world(PERFECT, 0);
    w.run_for(ms(100));
    let long = Rng(5).bytes(5000);
    let fits_exactly = Rng(6).bytes(504);
    w.client.send(w.now, 1, false, long.clone()).unwrap();
    w.client
        .send(w.now, 1, false, fits_exactly.clone())
        .unwrap();
    w.server.send(2, false, &long);
    let before = w.datagrams_from_client;
    w.run_for(ms(3000));
    assert_eq!(
        w.datagrams_from_client - before,
        5000usize.div_ceil(498) + 1
    );
    assert_eq!(
        w.server.received[1..],
        [(1, long.clone()), (1, fits_exactly)]
    );
    assert_eq!(messages(&w.events), [&long[..]]);
}

#[test]
fn idle_connection_is_kept_alive_and_quiet() {
    let mut w = world(PERFECT, 0);
    w.run_for(ms(120_500));
    assert_eq!(w.server.pings, 24);
    // opening, acknowledgement of the peer id, pings
    assert_eq!(w.datagrams_from_client, 2 + 24);
    assert_eq!(w.events, [Event::PeerIdAssigned(CLIENT_ID)]);
    assert_eq!(w.client.stats().rtt, Some(ms(20)));
}

#[test]
fn silence_times_out_after_thirty_seconds() {
    let mut c = Connection::new(START);
    let mut now = START;
    loop {
        let output = c.poll(now);
        let Some(deadline) = output.next_deadline else {
            assert_eq!(output.events, [Event::Closed(CloseReason::TimedOut)]);
            assert!(output.datagrams.is_empty());
            break;
        };
        assert!(output.events.is_empty());
        assert!(deadline > now);
        now = deadline;
    }
    assert_eq!(now - START, ms(30_000));
    assert!(c.is_closed());
    assert_eq!(c.send(now, 0, true, vec![1]), Err(SendError::Closed));
}

#[test]
fn a_suspended_caller_does_not_time_out() {
    let mut w = world(PERFECT, 0);
    w.run_for(ms(1000));
    let resends = w.client.stats().resends;
    w.now += ms(600_000);
    w.run_for(ms(1000));
    assert!(!w.client.is_closed());
    assert_eq!(w.client.stats().resends, resends);
}

#[test]
fn local_goodbye_follows_queued_messages() {
    let mut w = world(PERFECT, 0);
    w.run_for(ms(100));
    w.client
        .send(w.now, 0, true, b"last words".to_vec())
        .unwrap();
    w.client.disconnect(w.now);
    w.run_for(ms(100));
    assert!(w.client.is_closed());
    assert_eq!(w.events.last(), Some(&Event::Closed(CloseReason::Local)));
    assert_eq!(w.server.received.last(), Some(&(0, b"last words".to_vec())));
    assert!(w.server.said_goodbye);
}

#[test]
fn remote_goodbye_comes_after_the_messages_before_it() {
    let mut w = world(PERFECT, 0);
    w.run_for(ms(100));
    w.server.send(0, false, b"kicked");
    w.server.goodbye();
    w.run_for(ms(100));
    let closed = Event::Closed(CloseReason::Remote);
    assert_eq!(w.events[1..], [Event::Message(b"kicked".to_vec()), closed]);
    assert!(w.client.is_closed());
}

#[test]
fn conflicting_packets_end_the_connection() {
    let mut c = Connection::new(START);
    c.poll(START);
    c.receive_datagram(START, &from_server(&[3, 0xff, 0xde, 1, 5]))
        .unwrap();
    c.receive_datagram(START, &from_server(&[3, 0xff, 0xde, 1, 5]))
        .unwrap();
    assert!(!c.is_closed());
    c.receive_datagram(START, &from_server(&[3, 0xff, 0xde, 1, 5, 5]))
        .unwrap();
    let output = c.poll(START);
    assert_eq!(output.events, [Event::Closed(CloseReason::Corrupted)]);
    assert_eq!(output.datagrams.last().unwrap()[7..], [0, 3]);
}

#[test]
fn a_bad_packet_inside_a_reliable_one_does_not_block_later_ones() {
    let mut c = Connection::new(START);
    c.poll(START);
    let nested = from_server(&[3, 0xff, 0xdc, 3, 0, 0, 1, 1]);
    assert_eq!(
        c.receive_datagram(START, &nested),
        Err(DatagramError::NestedReliable)
    );
    c.receive_datagram(START, &from_server(&[3, 0xff, 0xdd, 1, 7, 7]))
        .unwrap();
    assert_eq!(c.poll(START).events, [Event::Message(vec![7, 7])]);
}

#[test]
fn only_the_server_is_listened_to() {
    let mut c = Connection::new(START);
    let mut datagram = from_server(&[1, 7, 7]);
    datagram[5] = 2;
    assert_eq!(
        c.receive_datagram(START, &datagram),
        Err(DatagramError::NotFromServer(2))
    );
    assert!(c.poll(START).events.is_empty());
}

#[test]
fn refuses_what_cannot_be_sent() {
    let mut c = Connection::new(START);
    assert_eq!(
        c.send(START, 3, true, vec![1]),
        Err(SendError::BadChannel(3))
    );
    assert_eq!(c.send(START, 0, true, vec![]), Err(SendError::Empty));
    let huge = 17 * 1024 * 1024;
    assert_eq!(
        c.send(START, 0, true, vec![0; huge]),
        Err(SendError::TooLarge(huge))
    );
}

#[test]
fn arbitrary_input_never_panics() {
    let mut rng = Rng(42);
    for _ in 0..300 {
        let mut c = Connection::new(START);
        let mut now = START;
        for _ in 0..300 {
            let len = rng.below(24) as usize;
            let mut body = rng.bytes(len);
            for byte in &mut body {
                // Small numbers hit valid types, chunk counts and so on far more often.
                if rng.below(4) != 0 {
                    *byte %= 4;
                }
            }
            if rng.below(2) == 0 {
                let seqnum = 65500u16.wrapping_add(rng.below(6) as u16).to_be_bytes();
                body.splice(0..0, [3, seqnum[0], seqnum[1]]);
            }
            let mut datagram = from_server(&body);
            datagram[6] = rng.below(4) as u8;
            let _ = c.receive_datagram(now, &datagram);
            now += ms(rng.below(50));
            c.poll(now);
        }
    }
}
