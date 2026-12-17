//! Storage facade boundaries, independent of guest conversion/validation tests.
use super::*;
use binary_data::Buffer;

#[test]
fn storage_range_failures_do_not_partially_copy_or_mutate() {
    let nan = f64::from_bits(0x7ff0_1234_5678_9abc);
    assert!(nan.is_nan());
    let original = nan.to_le_bytes();
    let mut buffer = Buffer {
        data: Some(vec![0; original.len()]),
        max: None,
        pending: None,
        shared: None,
    };
    // These bytes deliberately include a noncanonical binary64 NaN payload.
    // The storage layer copies raw bits without floating-point canonicalization.
    assert_eq!(buffer.write_scalar(0, &original), Some(()));
    let mut raw = [0; 8];
    assert_eq!(buffer.read_bytes(0, &mut raw), Some(()));
    assert_eq!(raw, original);
    assert_eq!(buffer.write_scalar(0, &[0; 8]), Some(()));
    assert_eq!(buffer.write_bytes(0, &original), Some(()));
    assert_eq!(buffer.read_scalar(0, 8), Some(original));
    for (offset, length) in [(7, 2), (8, 1), (u64::MAX, 1), (u64::MAX - 1, 8)] {
        let mut output = [0xa5; 8];
        assert_eq!(buffer.read_bytes(offset, &mut output[..length]), None);
        assert_eq!(output, [0xa5; 8]);
        assert_eq!(buffer.write_bytes(offset, &[0xff; 8][..length]), None);
        assert_eq!(buffer.read_scalar(0, 8), Some(original));
    }
    for width in [0, 3, 5, 9] {
        assert_eq!(buffer.read_scalar(0, width), None);
        assert_eq!(buffer.write_scalar(0, &[0xff; 9][..width]), None);
    }
    assert_eq!(buffer.read_byte(u64::MAX), None);
    assert_eq!(buffer.write_byte(u64::MAX, 0), None);
    assert_eq!(buffer.read_scalar(0, 8), Some(original));
}

#[test]
fn storage_access_uses_initialized_length_and_distinguishes_empty_from_detached() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let value = vm.new_buffer(4097, None, vm.buffer_prototype).unwrap();
    let JsValue::Object(id) = value else {
        panic!("buffer expected")
    };
    assert_eq!(vm.buffer(id).unwrap().attached_length(), Some(0));
    assert_eq!(vm.buffer(id).unwrap().read_scalar(0, 1), None);
    assert_eq!(vm.buffer(id).unwrap().read_bytes(0, &mut []), Some(()));
    assert!(!vm.fill_buffer_chunk(id).unwrap());
    assert_eq!(vm.buffer(id).unwrap().attached_length(), Some(4096));
    assert_eq!(vm.buffer(id).unwrap().read_byte(4096), None);
    let mut crossing = [0xa5; 2];
    assert_eq!(vm.buffer(id).unwrap().read_bytes(4095, &mut crossing), None);
    assert_eq!(crossing, [0xa5; 2]);
    assert!(vm.fill_buffer_chunk(id).unwrap());
    assert_eq!(vm.buffer(id).unwrap().read_byte(4096), Some(0));
    // A native call cannot turn an arbitrary backing length into unbounded work.
    let mut oversized = [0xa5; 4097];
    assert_eq!(vm.buffer(id).unwrap().read_bytes(0, &mut oversized), None);
    assert_eq!(oversized, [0xa5; 4097]);
    assert_eq!(vm.buffer_mut(id).unwrap().write_bytes(0, &oversized), None);
    assert_eq!(vm.buffer(id).unwrap().read_byte(0), Some(0));
    vm.retain(JsValue::Object(id));
    let detacher = vm.create_array_buffer_detacher().unwrap();
    vm.enqueue_call(detacher, JsValue::Undefined, vec![JsValue::Object(id)])
        .unwrap();
    while vm.run(&mut JsEmptyHost).unwrap() == JsRunResult::Yielded {}
    let buffer = vm.buffer(id).unwrap();
    assert!(buffer.is_detached());
    assert_eq!(buffer.attached_length(), None);
    assert_eq!(buffer.read_bytes(0, &mut []), None);
    assert_eq!(buffer.read_scalar(0, 1), None);
    assert_eq!(vm.buffer_mut(id).unwrap().write_bytes(0, &[]), None);
}
