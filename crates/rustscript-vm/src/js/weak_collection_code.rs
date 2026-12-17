//! Constructor Gets/Calls and IteratorClose run through ordinary VM frames.
use super::*;
use array_like::Code;

impl JsRuntime {
    pub(super) fn weak_collection_helper(&mut self, map: bool) -> Result<JsValue, JsError> {
        let name = if map {
            "[[weakCollection.constructMap]]"
        } else {
            "[[weakCollection.constructSet]]"
        };
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code(Vec::new());
        for (dst, name) in [(0, "newTarget"), (1, "iterable"), (2, "intrinsic")] {
            c.emit(I::GetName {
                dst,
                name: name.into(),
            });
        }
        c.constant(3, C::Undefined);
        c.constant(4, C::Null);
        c.constant(5, C::Number(0.0));
        c.constant(6, C::Number(1.0));
        c.constant(11, C::Boolean(map));
        c.constant(41, C::String(key("prototype").into()));
        c.get(7, 0, 41);
        c.native(7, "prototype", &[7, 11, 0]);
        c.native(0, "new", &[11, 7]);
        c.binary(40, B::StrictEqual, 1, 3);
        let not_undefined = c.unless(40);
        c.ret(0);
        c.patch(not_undefined, c.at());
        c.binary(40, B::StrictEqual, 1, 4);
        let not_null = c.unless(40);
        c.ret(0);
        c.patch(not_null, c.at());
        c.constant(41, C::String(key(if map { "set" } else { "add" }).into()));
        c.get(7, 0, 41);
        c.native(7, "callable", &[7]);
        c.emit(I::GetIterator { dst: 8, value: 1 });
        let start = c.at();
        c.emit(I::IteratorStep {
            dst: 12,
            iterator: 8,
        });
        let done = c.unless(12);
        c.emit(I::IteratorValue {
            dst: 13,
            iterator: 8,
        });
        let handler = c.emit(I::PushFinally { target: 0 });
        if map {
            c.native(13, "object", &[13]);
            c.get(14, 13, 5);
            c.get(15, 13, 6);
            c.call(44, 7, 0, &[14, 15]);
        } else {
            c.call(44, 7, 0, &[13]);
        }
        c.emit(I::PopFinally);
        c.back(start);
        c.patch(done, c.at());
        c.ret(0);
        c.patch(handler, c.at());
        c.emit(I::IteratorClose { iterator: 8 });
        c.emit(I::EndFinally);
        self.save_helper(
            name.into(),
            vec!["newTarget".into(), "iterable".into(), "intrinsic".into()],
            c.0,
            46,
        )
    }
}
