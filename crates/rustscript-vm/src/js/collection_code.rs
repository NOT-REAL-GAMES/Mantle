//! Observable collection protocols are small verified continuations. Register
//! cursors are private heap objects, so callbacks and GC cannot invalidate them.
use super::*;
use array_like::Code;
fn begin() -> Code {
    let mut c = Code(Vec::new());
    for (dst, name) in [
        (0, "object"),
        (1, "first"),
        (2, "intrinsic"),
        (10, "second"),
        (11, "third"),
    ] {
        c.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    c.constant(3, C::Undefined);
    c.constant(4, C::Null);
    c.constant(5, C::Number(0.0));
    c.constant(6, C::Number(1.0));
    c
}
fn get(c: &mut Code, dst: u16, object: u16, name: &str) {
    c.constant(41, C::String(key(name).into()));
    c.get(dst, object, 41);
}
fn close(c: &mut Code, patch: usize, iterator: u16) {
    c.patch(patch, c.at());
    c.emit(I::IteratorClose { iterator });
    c.emit(I::EndFinally);
}
fn copy(c: &mut Code, source: u16, result: u16) {
    c.native(25, "cursor", &[source]);
    let start = c.at();
    c.native(26, "step", &[25]);
    let done = c.unless(26);
    c.native(27, "key", &[25]);
    c.native(44, "put", &[result, 27, 3]);
    c.back(start);
    c.patch(done, c.at());
}
fn false_return(c: &mut Code) {
    c.constant(44, C::Boolean(false));
    c.ret(44);
}
fn true_return(c: &mut Code) {
    c.constant(44, C::Boolean(true));
    c.ret(44);
}
impl JsRuntime {
    pub(super) fn collection_helper(&mut self, operation: &str) -> Result<JsValue, JsError> {
        let name = format!("[[collection.{operation}]]");
        if let Some(helper) = self.cached_helper(&name) {
            return Ok(helper);
        }
        let mut c = begin();
        match operation {
            "constructMap" | "constructSet" => {
                let map = operation == "constructMap";
                c.constant(11, C::Boolean(map));
                get(&mut c, 7, 0, "prototype");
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
                get(&mut c, 7, 0, if map { "set" } else { "add" });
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
                close(&mut c, handler, 8);
            }
            "clear" => {
                let start = c.at();
                c.native(7, "clearStep", &[0]);
                let done = c.unless(7);
                c.back(start);
                c.patch(done, c.at());
                c.ret(3);
            }
            "forEach" => {
                c.native(1, "callable", &[1]);
                c.native(7, "cursor", &[0]);
                let start = c.at();
                c.native(8, "step", &[7]);
                let done = c.unless(8);
                c.native(9, "key", &[7]);
                let set = c.unless(11);
                c.native(12, "value", &[7]);
                let ready = c.jump();
                c.patch(set, c.at());
                c.mov(12, 9);
                c.patch(ready, c.at());
                c.call(44, 1, 10, &[12, 9, 0]);
                c.back(start);
                c.patch(done, c.at());
                c.ret(3);
            }
            "groupBy" | "groupByObject" => {
                let object = operation == "groupByObject";
                c.native(1, "coercible", &[1]);
                c.native(10, "callable", &[10]);
                c.emit(I::GetIterator { dst: 7, value: 1 });
                if object {
                    c.native(0, "groupTarget", &[]);
                } else {
                    c.constant(11, C::Boolean(true));
                    c.native(0, "new", &[11, 3]);
                }
                c.mov(8, 5);
                let start = c.at();
                let limit = c.emit(I::PushFinally { target: 0 });
                c.native(44, "groupLimit", &[8]);
                c.emit(I::PopFinally);
                c.emit(I::IteratorStep {
                    dst: 9,
                    iterator: 7,
                });
                let done = c.unless(9);
                c.emit(I::IteratorValue {
                    dst: 12,
                    iterator: 7,
                });
                let callback = c.emit(I::PushFinally { target: 0 });
                c.call(13, 10, 3, &[12, 8]);
                if object {
                    c.emit(I::ToPropertyKey { dst: 13, value: 13 });
                    c.native(44, "groupProperty", &[0, 13, 12]);
                } else {
                    c.native(44, "group", &[0, 13, 12]);
                }
                c.emit(I::PopFinally);
                c.increment(8);
                c.back(start);
                c.patch(done, c.at());
                c.ret(0);
                c.patch(limit, c.at());
                close(&mut c, callback, 7);
            }
            "union"
            | "intersection"
            | "difference"
            | "symmetricDifference"
            | "isSubsetOf"
            | "isSupersetOf"
            | "isDisjointFrom" => {
                // GetSetRecord order is observable even when size permits an
                // immediate answer: object, size/ToNumber, has, keys.
                c.native(1, "object", &[1]);
                get(&mut c, 8, 1, "size");
                c.number(8, 8);
                c.native(8, "setSize", &[8]);
                get(&mut c, 9, 1, "has");
                c.native(9, "callable", &[9]);
                get(&mut c, 10, 1, "keys");
                c.native(10, "callable", &[10]);
                c.native(12, "size", &[0]);
                c.constant(11, C::Boolean(false));
                match operation {
                    "union" | "symmetricDifference" => {
                        c.emit(I::GetIteratorFromMethod {
                            dst: 14,
                            value: 1,
                            method: 10,
                        });
                        c.native(13, "new", &[11, 3]);
                        copy(&mut c, 0, 13);
                        let start = c.at();
                        c.emit(I::IteratorStep {
                            dst: 17,
                            iterator: 14,
                        });
                        let done = c.unless(17);
                        c.emit(I::IteratorValue {
                            dst: 16,
                            iterator: 14,
                        });
                        if operation == "symmetricDifference" {
                            c.native(17, "has", &[0, 16]);
                            let absent = c.unless(17);
                            c.native(44, "delete", &[13, 16]);
                            let next = c.jump();
                            c.patch(absent, c.at());
                            c.native(44, "put", &[13, 16, 3]);
                            c.patch(next, c.at());
                        } else {
                            c.native(44, "put", &[13, 16, 3]);
                        }
                        c.back(start);
                        c.patch(done, c.at());
                        c.ret(13);
                    }
                    "difference" | "intersection" => {
                        c.native(13, "new", &[11, 3]);
                        if operation == "difference" {
                            copy(&mut c, 0, 13);
                        }
                        c.binary(17, B::LessEqual, 12, 8);
                        let keys_side = c.unless(17);
                        c.native(
                            15,
                            "cursor",
                            &[if operation == "difference" { 13 } else { 0 }],
                        );
                        let start = c.at();
                        c.native(17, "step", &[15]);
                        let done = c.unless(17);
                        c.native(16, "key", &[15]);
                        c.call(17, 9, 1, &[16]);
                        let missing = c.unless(17);
                        c.native(
                            44,
                            if operation == "difference" {
                                "delete"
                            } else {
                                "put"
                            },
                            &[13, 16, 3],
                        );
                        c.patch(missing, c.at());
                        c.back(start);
                        c.patch(done, c.at());
                        c.ret(13);
                        c.patch(keys_side, c.at());
                        c.emit(I::GetIteratorFromMethod {
                            dst: 14,
                            value: 1,
                            method: 10,
                        });
                        let start = c.at();
                        c.emit(I::IteratorStep {
                            dst: 17,
                            iterator: 14,
                        });
                        let done = c.unless(17);
                        c.emit(I::IteratorValue {
                            dst: 16,
                            iterator: 14,
                        });
                        if operation == "intersection" {
                            c.native(17, "has", &[0, 16]);
                            let absent = c.unless(17);
                            c.native(44, "put", &[13, 16, 3]);
                            c.patch(absent, c.at());
                        } else {
                            c.native(44, "delete", &[13, 16]);
                        }
                        c.back(start);
                        c.patch(done, c.at());
                        c.ret(13);
                    }
                    "isSubsetOf" | "isSupersetOf" | "isDisjointFrom" => {
                        if operation != "isDisjointFrom" {
                            c.binary(
                                17,
                                if operation == "isSubsetOf" {
                                    B::Greater
                                } else {
                                    B::Less
                                },
                                12,
                                8,
                            );
                            let possible = c.unless(17);
                            false_return(&mut c);
                            c.patch(possible, c.at());
                        }
                        let keys_side = if operation == "isDisjointFrom" {
                            c.binary(17, B::LessEqual, 12, 8);
                            Some(c.unless(17))
                        } else {
                            None
                        };
                        if operation != "isSupersetOf" {
                            c.native(15, "cursor", &[0]);
                            let start = c.at();
                            c.native(17, "step", &[15]);
                            let done = c.unless(17);
                            c.native(16, "key", &[15]);
                            c.call(17, 9, 1, &[16]);
                            if operation == "isSubsetOf" {
                                let absent = c.unless(17);
                                c.back(start);
                                c.patch(absent, c.at());
                                false_return(&mut c);
                            } else {
                                let absent = c.unless(17);
                                false_return(&mut c);
                                c.patch(absent, c.at());
                                c.back(start);
                            }
                            c.patch(done, c.at());
                            true_return(&mut c);
                        }
                        if operation != "isSubsetOf" {
                            if let Some(branch) = keys_side {
                                c.patch(branch, c.at());
                            }
                            c.emit(I::GetIteratorFromMethod {
                                dst: 14,
                                value: 1,
                                method: 10,
                            });
                            let start = c.at();
                            c.emit(I::IteratorStep {
                                dst: 17,
                                iterator: 14,
                            });
                            let done = c.unless(17);
                            c.emit(I::IteratorValue {
                                dst: 16,
                                iterator: 14,
                            });
                            c.native(17, "has", &[0, 16]);
                            let test = if operation == "isSupersetOf" {
                                c.unless(17)
                            } else {
                                let absent = c.unless(17);
                                let fail = c.jump();
                                c.patch(absent, c.at());
                                c.back(start);
                                fail
                            };
                            if operation == "isSupersetOf" {
                                c.back(start);
                            }
                            c.patch(test, c.at());
                            // Early normal completion closes, and a close error
                            // takes precedence over the proposed false result.
                            let handler = c.emit(I::PushFinally { target: 0 });
                            let run = c.emit(I::RunFinally { resume: 0 });
                            let resume = c.at();
                            false_return(&mut c);
                            if let I::RunFinally { resume: r } = &mut c.0[run] {
                                *r = resume;
                            }
                            c.patch(done, c.at());
                            true_return(&mut c);
                            close(&mut c, handler, 14);
                        }
                    }
                    _ => unreachable!(),
                }
            }
            _ => return Err(invalid()),
        }
        self.save_helper(
            name,
            vec![
                "object".into(),
                "first".into(),
                "intrinsic".into(),
                "second".into(),
                "third".into(),
            ],
            c.0,
            48,
        )
    }
}
