use super::super::array_like::Code;
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
impl JsRuntime {
    pub(super) fn class_initialization_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[InitializeClassElements]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(vec![]);
        for (dst, name) in ["class", "receiver", "static", "intrinsic"]
            .iter()
            .enumerate()
        {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(4, C::Undefined);
        c.constant(5, C::Number(0.0));
        c.constant(6, C::Number(1.0));
        fn native(c: &mut Code, dst: u16, action: &str, value: bool) {
            c.constant(13, C::String(key(action).into()));
            let args = if value {
                vec![13, 0, 1, 2, 8, 10]
            } else {
                vec![13, 0, 1, 2, 8]
            };
            c.call(dst, 3, 4, &args);
        }
        native(&mut c, 7, "count", false);
        c.mov(8, 5);
        let methods = c.at();
        c.binary(9, B::Less, 8, 7);
        let methods_end = c.unless(9);
        native(&mut c, 9, "method", false);
        c.binary(8, B::Add, 8, 6);
        c.emit(I::Jump { target: methods });
        c.patch(methods_end, c.at());
        c.mov(8, 5);
        let fields = c.at();
        c.binary(9, B::Less, 8, 7);
        let fields_end = c.unless(9);
        c.mov(10, 4);
        native(&mut c, 11, "initializer", false);
        c.binary(9, B::StrictNotEqual, 11, 4);
        let absent = c.unless(9);
        native(&mut c, 9, "block", false);
        let field = c.unless(9);
        c.call(10, 11, 1, &[]);
        let called = c.jump();
        c.patch(field, c.at());
        native(&mut c, 12, "key", false);
        c.call(10, 11, 1, &[12]);
        c.patch(called, c.at());
        c.patch(absent, c.at());
        native(&mut c, 9, "define", true);
        c.binary(8, B::Add, 8, 6);
        c.emit(I::Jump { target: fields });
        c.patch(fields_end, c.at());
        c.ret(1);
        self.save_helper(
            name.into(),
            vec![
                "class".into(),
                "receiver".into(),
                "static".into(),
                "intrinsic".into(),
            ],
            c.0,
            14,
        )
    }
}
