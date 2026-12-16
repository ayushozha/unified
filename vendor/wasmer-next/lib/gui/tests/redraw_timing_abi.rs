use wasmer_gui::abi::events::{Event, EventHeader, WindowRedrawTimingEvent};

#[test]
fn redraw_events_keep_the_header_and_optional_timing_on_the_wire() {
    let header = EventHeader {
        window: 3,
        timestamp: 0x1000_0000_0000_0020,
        flags: 9,
        sequence: 14,
        ..EventHeader::default()
    };
    let no_timing = Event::WindowRedrawRequested(None);
    let timing = WindowRedrawTimingEvent {
        callback_timestamp: header.timestamp - 5,
        target_timestamp: header.timestamp + 55,
    };
    let timed = Event::WindowRedrawRequested(Some(timing.clone()));
    let mut records = Vec::new();
    assert_eq!(no_timing.encode(&header, &mut records), 32);
    assert_eq!(timed.encode(&header, &mut records), 48);
    assert_eq!(Event::decode(&records), Some((header, no_timing, 32)));

    let record = &records[32..];
    assert_eq!(&record[4..8], &0x407u32.to_le_bytes());
    assert_eq!(&record[16..24], &header.timestamp.to_le_bytes());
    assert_eq!(&record[32..40], &timing.callback_timestamp.to_le_bytes());
    assert_eq!(&record[40..48], &timing.target_timestamp.to_le_bytes());
    assert_eq!(Event::decode(record), Some((header, timed.clone(), 48)));
    assert_eq!(Event::decode(&record[..40]), None);

    let mut extension = record.to_vec();
    extension.extend_from_slice(&[0; 8]);
    extension[..4].copy_from_slice(&56u32.to_le_bytes());
    assert_eq!(Event::decode(&extension), Some((header, timed, 56)));
    extension[..4].copy_from_slice(&40u32.to_le_bytes());
    assert_eq!(Event::decode(&extension), None);
}
