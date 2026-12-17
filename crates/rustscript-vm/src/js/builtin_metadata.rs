//! Intrinsic metadata shared by the ES5 baseline and modern JavaScript.
//!
//! Arity, constructor prototype attributes, and numeric constants follow ECMA-262
//! 5.1, clauses 15.1–15.11: https://262.ecma-international.org/5.1/#sec-15
//! Function `length` and `name` remain configurable as in current ECMA-262;
//! historical tests expecting non-configurable lengths are a version difference.
use super::*;

fn builtin_length(name: &str) -> Option<u8> {
    if typed_arrays::Element::from_name(name).is_some() {
        return Some(3);
    }
    Some(match name {
        "BigInt" => 1,
        "BigInt.prototype.toString"
        | "BigInt.prototype.valueOf"
        | "BigInt.prototype.toLocaleString" => 0,
        "BigInt.asIntN" | "BigInt.asUintN" => 2,
        "Map"
        | "Set"
        | "WeakMap"
        | "WeakSet"
        | "Iterator"
        | "WeakRef.prototype.deref"
        | "Map.prototype.clear"
        | "Map.prototype.entries"
        | "Map.prototype.keys"
        | "Map.prototype.values"
        | "get Map.prototype.size"
        | "get Map[Symbol.species]"
        | "RegExp.get [Symbol.species]"
        | "RegExpStringIterator.prototype.next"
        | "Set.prototype.clear"
        | "Set.prototype.entries"
        | "Set.prototype.keys"
        | "Set.prototype.values"
        | "get Set.prototype.size"
        | "get Set[Symbol.species]"
        | "MapIterator.prototype.next"
        | "SetIterator.prototype.next"
        | "Iterator.prototype.toArray"
        | "IteratorHelper.prototype.next"
        | "IteratorHelper.prototype.return"
        | "IteratorWrapper.prototype.next"
        | "IteratorWrapper.prototype.return"
        | "get Iterator.prototype.constructor"
        | "get Iterator.prototype.[Symbol.toStringTag]" => 0,
        "Map.prototype.delete"
        | "WeakMap.prototype.delete"
        | "WeakMap.prototype.get"
        | "WeakMap.prototype.has"
        | "WeakSet.prototype.add"
        | "WeakSet.prototype.delete"
        | "WeakSet.prototype.has"
        | "Map.prototype.forEach"
        | "Map.prototype.get"
        | "Map.prototype.has"
        | "Set.prototype.add"
        | "Set.prototype.delete"
        | "Set.prototype.forEach"
        | "Set.prototype.has"
        | "Set.prototype.union"
        | "Set.prototype.intersection"
        | "Set.prototype.difference"
        | "Set.prototype.symmetricDifference"
        | "Set.prototype.isSubsetOf"
        | "Set.prototype.isSupersetOf"
        | "Set.prototype.isDisjointFrom"
        | "Iterator.from"
        | "Iterator.prototype.map"
        | "Iterator.prototype.filter"
        | "Iterator.prototype.take"
        | "Iterator.prototype.drop"
        | "Iterator.prototype.flatMap"
        | "Iterator.prototype.reduce"
        | "Iterator.prototype.forEach"
        | "Iterator.prototype.some"
        | "Iterator.prototype.every"
        | "Iterator.prototype.find"
        | "set Iterator.prototype.constructor"
        | "set Iterator.prototype.[Symbol.toStringTag]" => 1,
        "Map.groupBy"
        | "FinalizationRegistry.prototype.register"
        | "Object.groupBy"
        | "Object.prototype.__defineGetter__"
        | "Object.prototype.__defineSetter__"
        | "Map.prototype.set"
        | "WeakMap.prototype.set" => 2,
        "AggregateError" | "Promise.prototype.then" | "Proxy" | "Proxy.revocable" => 2,
        "Promise.withResolvers" | "get Promise[Symbol.species]" => 0,
        "Promise"
        | "AsyncFunction"
        | "Promise.prototype.catch"
        | "Promise.prototype.finally"
        | "Promise.all"
        | "Promise.allSettled"
        | "Promise.any"
        | "Promise.race"
        | "Promise.resolve"
        | "Promise.reject"
        | "Promise.try" => 1,
        "AsyncGeneratorFunction"
        | "AsyncGenerator.prototype.next"
        | "AsyncGenerator.prototype.return"
        | "AsyncGenerator.prototype.throw"
        | "AsyncFromSyncIterator.prototype.next"
        | "AsyncFromSyncIterator.prototype.return"
        | "AsyncFromSyncIterator.prototype.throw"
        | "GeneratorFunction"
        | "Generator.prototype.next"
        | "Generator.prototype.return"
        | "Generator.prototype.throw" => 1,
        "TypedArray.prototype.copyWithin"
        | "TypedArray.prototype.slice"
        | "TypedArray.prototype.subarray"
        | "TypedArray.prototype.with" => 2,
        "TypedArray.of"
        | "TypedArray.prototype.entries"
        | "TypedArray.prototype.keys"
        | "TypedArray.prototype.values"
        | "TypedArray.prototype.reverse"
        | "TypedArray.prototype.toLocaleString"
        | "TypedArray.prototype.toReversed" => 0,
        "TypedArray.from"
        | "TypedArray.prototype.at"
        | "TypedArray.prototype.every"
        | "TypedArray.prototype.fill"
        | "TypedArray.prototype.filter"
        | "TypedArray.prototype.find"
        | "TypedArray.prototype.findIndex"
        | "TypedArray.prototype.findLast"
        | "TypedArray.prototype.findLastIndex"
        | "TypedArray.prototype.forEach"
        | "TypedArray.prototype.includes"
        | "TypedArray.prototype.indexOf"
        | "TypedArray.prototype.join"
        | "TypedArray.prototype.lastIndexOf"
        | "TypedArray.prototype.map"
        | "TypedArray.prototype.reduce"
        | "TypedArray.prototype.reduceRight"
        | "TypedArray.prototype.set"
        | "TypedArray.prototype.some"
        | "TypedArray.prototype.sort"
        | "TypedArray.prototype.toSorted" => 1,
        "TypedArray"
        | "TypedArray.get [Symbol.species]"
        | "TypedArray.prototype.get buffer"
        | "TypedArray.prototype.get byteLength"
        | "TypedArray.prototype.get byteOffset"
        | "TypedArray.prototype.get length"
        | "TypedArray.prototype.get [Symbol.toStringTag]" => 0,
        "ArrayBuffer.prototype.transfer"
        | "ArrayBuffer.prototype.transferToFixedLength"
        | "SharedArrayBuffer.get [Symbol.species]"
        | "SharedArrayBuffer.prototype.get byteLength"
        | "SharedArrayBuffer.prototype.get growable"
        | "SharedArrayBuffer.prototype.get maxByteLength"
        | "ArrayBuffer.get [Symbol.species]"
        | "ArrayBuffer.prototype.get byteLength"
        | "ArrayBuffer.prototype.get maxByteLength"
        | "ArrayBuffer.prototype.get resizable"
        | "ArrayBuffer.prototype.get detached"
        | "DataView.prototype.get buffer"
        | "DataView.prototype.get byteLength"
        | "DataView.prototype.get byteOffset"
        | "Symbol"
        | "Symbol.prototype.description"
        | "Symbol.prototype.toString"
        | "Symbol.prototype.valueOf"
        | "Function.prototype.empty"
        | "ThrowTypeError"
        | "Object.prototype.toString"
        | "Object.prototype.valueOf"
        | "Function.prototype.toString"
        | "Array.get [Symbol.species]"
        | "Array.of"
        | "Object.prototype.toLocaleString"
        | "Array.prototype.toLocaleString"
        | "Array.prototype.flat"
        | "Array.prototype.toReversed"
        | "Array.prototype.pop"
        | "Array.prototype.shift"
        | "Array.prototype.reverse"
        | "Array.prototype.toString"
        | "Array.prototype.keys"
        | "Array.prototype.values"
        | "Array.prototype.entries"
        | "ArrayIterator.prototype.next"
        | "StringIterator.prototype.next"
        | "[[asyncIterator.self]]"
        | "Iterator.prototype.[Symbol.iterator]"
        | "String.prototype.[Symbol.iterator]"
        | "String.prototype.toString"
        | "String.prototype.valueOf"
        | "String.prototype.toLowerCase"
        | "String.prototype.toUpperCase"
        | "String.prototype.trim"
        | "String.prototype.trimStart"
        | "String.prototype.trimEnd"
        | "String.prototype.isWellFormed"
        | "String.prototype.toWellFormed"
        | "String.prototype.normalize"
        | "String.prototype.toLocaleLowerCase"
        | "String.prototype.toLocaleUpperCase"
        | "String.prototype.big"
        | "String.prototype.blink"
        | "String.prototype.bold"
        | "String.prototype.fixed"
        | "String.prototype.italics"
        | "String.prototype.small"
        | "String.prototype.strike"
        | "String.prototype.sub"
        | "String.prototype.sup"
        | "Number.prototype.valueOf"
        | "Number.prototype.toLocaleString"
        | "Boolean.prototype.toString"
        | "Boolean.prototype.valueOf"
        | "Date.now"
        | "Date.prototype.getTime"
        | "Date.prototype.getFullYear"
        | "Date.prototype.getUTCFullYear"
        | "Date.prototype.getYear"
        | "Date.prototype.getMonth"
        | "Date.prototype.getUTCMonth"
        | "Date.prototype.getDate"
        | "Date.prototype.getUTCDate"
        | "Date.prototype.getDay"
        | "Date.prototype.getUTCDay"
        | "Date.prototype.getHours"
        | "Date.prototype.getUTCHours"
        | "Date.prototype.getMinutes"
        | "Date.prototype.getUTCMinutes"
        | "Date.prototype.getSeconds"
        | "Date.prototype.getUTCSeconds"
        | "Date.prototype.getMilliseconds"
        | "Date.prototype.getUTCMilliseconds"
        | "Date.prototype.getTimezoneOffset"
        | "Date.prototype.valueOf"
        | "Date.prototype.toString"
        | "Date.prototype.toDateString"
        | "Date.prototype.toTimeString"
        | "Date.prototype.toLocaleString"
        | "Date.prototype.toLocaleDateString"
        | "Date.prototype.toLocaleTimeString"
        | "Date.prototype.toISOString"
        | "Date.prototype.toUTCString"
        | "RegExp.prototype.toString"
        | "RegExp.prototype.get source"
        | "RegExp.prototype.get flags"
        | "RegExp.prototype.get global"
        | "RegExp.prototype.get ignoreCase"
        | "RegExp.prototype.get multiline"
        | "RegExp.prototype.get sticky"
        | "RegExp.prototype.get dotAll"
        | "RegExp.prototype.get hasIndices"
        | "RegExp.prototype.get unicode"
        | "RegExp.prototype.get unicodeSets"
        | "Error.prototype.toString"
        | "Math.random"
        | "realm.create"
        | "[[content.legacyProtoGet]]" => 0,
        "ArrayBuffer"
        | "DataView"
        | "SharedArrayBuffer"
        | "SharedArrayBuffer.prototype.grow"
        | "Atomics.isLockFree"
        | "ArrayBuffer.isView"
        | "ArrayBuffer.prototype.resize"
        | "test262.detachArrayBuffer"
        | "sharedMemory.export"
        | "realm.evalScript"
        | "DataView.prototype.getInt8"
        | "DataView.prototype.getUint8"
        | "DataView.prototype.getInt16"
        | "DataView.prototype.getUint16"
        | "DataView.prototype.getInt32"
        | "DataView.prototype.getUint32"
        | "DataView.prototype.getFloat16"
        | "DataView.prototype.getFloat32"
        | "DataView.prototype.getFloat64"
        | "DataView.prototype.getBigInt64"
        | "DataView.prototype.getBigUint64"
        | "Symbol.for"
        | "Symbol.keyFor"
        | "Symbol.prototype.@@toPrimitive"
        | "Date.prototype.[Symbol.toPrimitive]"
        | "Object.getOwnPropertySymbols"
        | "Reflect.ownKeys"
        | "Reflect.getPrototypeOf"
        | "Reflect.isExtensible"
        | "Reflect.preventExtensions"
        | "Object"
        | "Function"
        | "Array"
        | "String"
        | "Number"
        | "Boolean"
        | "Error"
        | "TypeError"
        | "ReferenceError"
        | "SyntaxError"
        | "RangeError"
        | "URIError"
        | "EvalError"
        | "parseFloat"
        | "isNaN"
        | "isFinite"
        | "eval"
        | "queueMicrotask"
        | "encodeURI"
        | "decodeURI"
        | "encodeURIComponent"
        | "decodeURIComponent"
        | "escape"
        | "unescape"
        | "Object.prototype.hasOwnProperty"
        | "Object.prototype.propertyIsEnumerable"
        | "Object.prototype.isPrototypeOf"
        | "Function.prototype.call"
        | "Function.prototype.bind"
        | "Object.keys"
        | "Object.fromEntries"
        | "Object.getOwnPropertyDescriptors"
        | "Object.entries"
        | "Object.values"
        | "Object.getOwnPropertyNames"
        | "Object.getPrototypeOf"
        | "Object.preventExtensions"
        | "Object.isExtensible"
        | "Object.freeze"
        | "Object.seal"
        | "Object.isFrozen"
        | "Object.isSealed"
        | "Array.isArray"
        | "Array.from"
        | "Array.prototype.at"
        | "Array.prototype.fill"
        | "Array.prototype.find"
        | "Array.prototype.findIndex"
        | "Array.prototype.findLast"
        | "Array.prototype.findLastIndex"
        | "Array.prototype.toSorted"
        | "Array.prototype.flatMap"
        | "Array.prototype.push"
        | "Array.prototype.unshift"
        | "Array.prototype.join"
        | "Array.prototype.concat"
        | "Array.prototype.indexOf"
        | "Array.prototype.lastIndexOf"
        | "Array.prototype.includes"
        | "Array.prototype.forEach"
        | "Array.prototype.map"
        | "Array.prototype.filter"
        | "Array.prototype.every"
        | "Array.prototype.some"
        | "Array.prototype.reduce"
        | "Array.prototype.reduceRight"
        | "Array.prototype.sort"
        | "String.fromCharCode"
        | "String.fromCodePoint"
        | "String.raw"
        | "String.prototype.charAt"
        | "String.prototype.charCodeAt"
        | "String.prototype.codePointAt"
        | "String.prototype.indexOf"
        | "String.prototype.lastIndexOf"
        | "String.prototype.concat"
        | "String.prototype.startsWith"
        | "String.prototype.endsWith"
        | "String.prototype.includes"
        | "String.prototype.repeat"
        | "String.prototype.at"
        | "WeakRef"
        | "FinalizationRegistry"
        | "FinalizationRegistry.prototype.unregister"
        | "RegExp.escape"
        | "Function.prototype.[Symbol.hasInstance]"
        | "Object.prototype.__lookupGetter__"
        | "Object.prototype.__lookupSetter__"
        | "String.prototype.localeCompare"
        | "String.prototype.padStart"
        | "String.prototype.padEnd"
        | "String.prototype.match"
        | "String.prototype.matchAll"
        | "String.prototype.search"
        | "RegExp.prototype.[Symbol.match]"
        | "RegExp.prototype.[Symbol.matchAll]"
        | "RegExp.prototype.[Symbol.search]"
        | "String.prototype.anchor"
        | "String.prototype.fontcolor"
        | "String.prototype.fontsize"
        | "String.prototype.link"
        | "Number.isNaN"
        | "Number.isFinite"
        | "Number.isInteger"
        | "Number.isSafeInteger"
        | "Number.prototype.toString"
        | "Number.prototype.toFixed"
        | "Number.prototype.toExponential"
        | "Number.prototype.toPrecision"
        | "Date.parse"
        | "Date.prototype.toJSON"
        | "Date.prototype.setTime"
        | "Date.prototype.setYear"
        | "Date.prototype.setDate"
        | "Date.prototype.setUTCDate"
        | "Date.prototype.setMilliseconds"
        | "Date.prototype.setUTCMilliseconds"
        | "RegExp.prototype.exec"
        | "RegExp.prototype.test"
        | "Math.abs"
        | "Math.floor"
        | "Math.ceil"
        | "Math.round"
        | "Math.trunc"
        | "Math.sqrt"
        | "Math.sin"
        | "Math.cos"
        | "Math.tan"
        | "Math.asin"
        | "Math.acos"
        | "Math.atan"
        | "Math.exp"
        | "Math.log"
        | "Math.log10"
        | "Math.sign"
        | "Math.acosh"
        | "Math.asinh"
        | "Math.atanh"
        | "Math.cbrt"
        | "Math.clz32"
        | "Math.cosh"
        | "Math.expm1"
        | "Math.f16round"
        | "Math.fround"
        | "Math.log1p"
        | "Math.log2"
        | "Math.sinh"
        | "Math.tanh"
        | "[[content.legacyProtoSet]]" => 1,
        "ArrayBuffer.prototype.slice"
        | "SharedArrayBuffer.prototype.slice"
        | "Atomics.load"
        | "DataView.prototype.setInt8"
        | "DataView.prototype.setUint8"
        | "DataView.prototype.setInt16"
        | "DataView.prototype.setUint16"
        | "DataView.prototype.setInt32"
        | "DataView.prototype.setUint32"
        | "DataView.prototype.setFloat16"
        | "DataView.prototype.setFloat32"
        | "DataView.prototype.setFloat64"
        | "DataView.prototype.setBigInt64"
        | "DataView.prototype.setBigUint64"
        | "RegExp"
        | "RegExp.prototype.compile"
        | "parseInt"
        | "Function.prototype.apply"
        | "Object.is"
        | "Object.hasOwn"
        | "Object.assign"
        | "Object.create"
        | "Object.setPrototypeOf"
        | "Object.defineProperties"
        | "Object.getOwnPropertyDescriptor"
        | "Reflect.get"
        | "Reflect.construct"
        | "Reflect.deleteProperty"
        | "Reflect.getOwnPropertyDescriptor"
        | "Reflect.has"
        | "Reflect.setPrototypeOf"
        | "JSON.parse"
        | "Array.prototype.copyWithin"
        | "Array.prototype.toSpliced"
        | "Array.prototype.with"
        | "Array.prototype.slice"
        | "Array.prototype.splice"
        | "String.prototype.substring"
        | "String.prototype.substr"
        | "String.prototype.slice"
        | "String.prototype.split"
        | "RegExp.prototype.[Symbol.split]"
        | "RegExp.prototype.[Symbol.replace]"
        | "String.prototype.replace"
        | "String.prototype.replaceAll"
        | "Math.pow"
        | "Math.min"
        | "Math.max"
        | "Math.hypot"
        | "Math.imul"
        | "Math.atan2" => 2,
        "Date.prototype.setMonth"
        | "Date.prototype.setUTCMonth"
        | "Date.prototype.setSeconds"
        | "Date.prototype.setUTCSeconds" => 2,
        "Object.defineProperty"
        | "Reflect.set"
        | "Reflect.apply"
        | "Reflect.defineProperty"
        | "JSON.stringify"
        | "Date.prototype.setFullYear"
        | "Date.prototype.setUTCFullYear"
        | "Date.prototype.setMinutes"
        | "Date.prototype.setUTCMinutes" => 3,
        "Atomics.add" | "Atomics.and" | "Atomics.exchange" | "Atomics.notify" | "Atomics.or"
        | "Atomics.store" | "Atomics.sub" | "Atomics.xor" => 3,
        "Atomics.compareExchange" | "Atomics.wait" | "Atomics.waitAsync" => 4,
        "Date.prototype.setHours" | "Date.prototype.setUTCHours" => 4,
        "Date" | "Date.UTC" => 7,
        // Internal continuation helpers are not exposed as intrinsic methods.
        _ => return None,
    })
}

pub(super) fn is_constructor(name: &str) -> bool {
    if name == "TypedArray" || typed_arrays::Element::from_name(name).is_some() {
        return true;
    }
    matches!(
        name,
        "ArrayBuffer"
            | "DataView"
            | "SharedArrayBuffer"
            | "Object"
            | "Symbol"
            | "BigInt"
            | "Function"
            | "GeneratorFunction"
            | "AsyncFunction"
            | "AsyncGeneratorFunction"
            | "Promise"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "WeakRef"
            | "FinalizationRegistry"
            | "Proxy"
            | "Iterator"
            | "AggregateError"
            | "Array"
            | "String"
            | "Number"
            | "Boolean"
            | "Date"
            | "RegExp"
            | "Error"
            | "TypeError"
            | "ReferenceError"
            | "SyntaxError"
            | "RangeError"
            | "URIError"
            | "EvalError"
    )
}

impl JsRuntime {
    pub(super) fn initialize_builtin_metadata(
        &mut self,
        id: u64,
        builtin: &str,
    ) -> Result<(), JsError> {
        let Some(length) = builtin_length(builtin) else {
            return Ok(());
        };
        let name = match builtin {
            "Function.prototype.empty" | "ThrowTypeError" => "",
            "Symbol.prototype.description" => "get description",
            "TypedArray.prototype.get [Symbol.toStringTag]" => "get [Symbol.toStringTag]",
            "Array.get [Symbol.species]"
            | "ArrayBuffer.get [Symbol.species]"
            | "SharedArrayBuffer.get [Symbol.species]"
            | "TypedArray.get [Symbol.species]"
            | "get Promise[Symbol.species]"
            | "get Map[Symbol.species]"
            | "get Set[Symbol.species]"
            | "RegExp.get [Symbol.species]" => "get [Symbol.species]",
            "RegExp.prototype.[Symbol.match]" => "[Symbol.match]",
            "RegExp.prototype.[Symbol.matchAll]" => "[Symbol.matchAll]",
            "RegExp.prototype.[Symbol.replace]" => "[Symbol.replace]",
            "RegExp.prototype.[Symbol.search]" => "[Symbol.search]",
            "RegExp.prototype.[Symbol.split]" => "[Symbol.split]",
            "get Map.prototype.size" | "get Set.prototype.size" => "get size",
            "get Iterator.prototype.constructor" => "get constructor",
            "set Iterator.prototype.constructor" => "set constructor",
            "get Iterator.prototype.[Symbol.toStringTag]" => "get [Symbol.toStringTag]",
            "set Iterator.prototype.[Symbol.toStringTag]" => "set [Symbol.toStringTag]",
            "[[asyncIterator.self]]" => "[Symbol.asyncIterator]",
            "Iterator.prototype.[Symbol.iterator]" | "String.prototype.[Symbol.iterator]" => {
                "[Symbol.iterator]"
            }
            "Symbol.prototype.@@toPrimitive" | "Date.prototype.[Symbol.toPrimitive]" => {
                "[Symbol.toPrimitive]"
            }
            "Function.prototype.[Symbol.hasInstance]" => "[Symbol.hasInstance]",
            "[[content.legacyProtoGet]]" => "get __proto__",
            "[[content.legacyProtoSet]]" => "set __proto__",
            _ => builtin.rsplit('.').next().expect("nonempty builtin name"),
        };
        for (key, value) in [
            ("length", JsValue::Number(f64::from(length))),
            ("name", JsValue::string(name)),
        ] {
            self.intrinsic_property(id, key, value, false, builtin != "ThrowTypeError")?;
        }
        if builtin == "ThrowTypeError" {
            // This poison-pill intrinsic is the exception to configurable
            // function metadata and must not acquire additional properties.
            self.get_object_mut(id)?.extensible = false;
        }
        Ok(())
    }

    pub(super) fn intrinsic_property(
        &mut self,
        id: u64,
        name: &str,
        value: JsValue,
        writable: bool,
        configurable: bool,
    ) -> Result<(), JsError> {
        self.hidden(id, name, value)?;
        let property = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|property| property.key == key(name))
            .expect("installed intrinsic property");
        property.writable = writable;
        property.configurable = configurable;
        Ok(())
    }

    pub(super) fn finish_intrinsic_metadata(&mut self) -> Result<(), JsError> {
        // This runs once before host globals or guest declarations are added.
        // Later page variables retain ordinary enumerable global bindings.
        for property in &mut self.get_object_mut(self.global_object)?.properties {
            property.enumerable = false;
        }
        self.initialize_builtin_metadata(self.function_prototype, "Function.prototype.empty")?;
        for name in [
            "Object",
            "Function",
            "Array",
            "String",
            "Number",
            "BigInt",
            "Boolean",
            "Date",
            "RegExp",
            "Error",
            "AggregateError",
            "TypeError",
            "ReferenceError",
            "SyntaxError",
            "RangeError",
            "URIError",
            "EvalError",
        ] {
            let JsValue::Object(id) = self.get_global(name) else {
                return Err(JsError::Internal("intrinsic constructor missing".into()));
            };
            let property = self
                .get_object_mut(id)?
                .properties
                .iter_mut()
                .find(|property| property.key == key("prototype"))
                .expect("intrinsic constructor prototype");
            property.writable = false;
            property.configurable = false;
        }
        let JsValue::Object(number) = self.get_global("Number") else {
            return Err(JsError::Internal("Number intrinsic missing".into()));
        };
        for (name, value) in [
            ("MAX_VALUE", f64::MAX),
            ("EPSILON", f64::EPSILON),
            ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
            ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
            // MIN_POSITIVE is the smallest *normal* value, not Number.MIN_VALUE.
            ("MIN_VALUE", f64::from_bits(1)),
            ("NaN", f64::NAN),
            ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
            ("POSITIVE_INFINITY", f64::INFINITY),
        ] {
            self.intrinsic_property(number, name, JsValue::Number(value), false, false)?;
        }
        let JsValue::Object(math) = self.get_global("Math") else {
            return Err(JsError::Internal("Math intrinsic missing".into()));
        };
        for (name, value) in [
            ("E", std::f64::consts::E),
            ("LN10", std::f64::consts::LN_10),
            ("LN2", std::f64::consts::LN_2),
            ("LOG2E", std::f64::consts::LOG2_E),
            ("LOG10E", std::f64::consts::LOG10_E),
            ("PI", std::f64::consts::PI),
            ("SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
            ("SQRT2", std::f64::consts::SQRT_2),
        ] {
            self.intrinsic_property(math, name, JsValue::Number(value), false, false)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_thrower_is_a_per_realm_intrinsic_and_survives_collection() {
        let mut runtime = JsRuntime::new(JsLimits::default());
        let thrower = runtime.builtin("ThrowTypeError").unwrap();
        // Nothing in the guest global object or retained handles roots it.
        runtime.collect();
        let again = runtime.builtin("ThrowTypeError").unwrap();
        assert_eq!(thrower, again);
        let JsValue::Object(id) = again else {
            unreachable!()
        };
        assert!(matches!(&runtime.get_object(id).unwrap().kind,
            ObjectKind::Builtin(name) if name == "ThrowTypeError"));
        let mut other = JsRuntime::new(JsLimits::default());
        assert_ne!(thrower, other.builtin("ThrowTypeError").unwrap());
    }
}
