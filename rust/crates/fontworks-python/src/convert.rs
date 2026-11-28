//! Python values to and from plist values, for attributes kept in the
//! font's lib and fontinfo.

use plist::Value;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

/// A plist value as Python: arrays become tuples, as FontForge returns them.
pub fn to_py(py: Python<'_>, v: &Value) -> PyResult<Py<PyAny>> {
    Ok(match v {
        Value::String(s) => s.into_pyobject(py)?.into_any().unbind(),
        Value::Boolean(b) => PyBool::new(py, *b).to_owned().into_any().unbind(),
        Value::Integer(i) => i.as_signed().unwrap_or(0).into_pyobject(py)?.into_any().unbind(),
        Value::Real(r) => r.into_pyobject(py)?.into_any().unbind(),
        Value::Data(d) => PyBytes::new(py, d).into_any().unbind(),
        Value::Array(a) => PyTuple::new(py, a.iter().map(|x| to_py(py, x)).collect::<PyResult<Vec<_>>>()?)?.into_any().unbind(),
        Value::Dictionary(d) => {
            let out = PyDict::new(py);
            d.iter().try_for_each(|(k, x)| out.set_item(k, to_py(py, x)?))?;
            out.into_any().unbind()
        }
        _ => py.None(),
    })
}

/// A Python value as plist; `None` when it has no plist form.
pub fn from_py(o: &Bound<'_, PyAny>) -> Option<Value> {
    if o.is_none() {
        return None;
    }
    if o.is_instance_of::<PyBool>() {
        return o.extract::<bool>().ok().map(Value::Boolean);
    }
    if o.is_instance_of::<PyInt>() {
        return o.extract::<i64>().ok().map(|i| Value::Integer(i.into()));
    }
    if o.is_instance_of::<PyFloat>() {
        return o.extract::<f64>().ok().map(Value::Real);
    }
    if o.is_instance_of::<PyString>() {
        return o.extract::<String>().ok().map(Value::String);
    }
    if o.is_instance_of::<PyBytes>() {
        return o.extract::<Vec<u8>>().ok().map(Value::Data);
    }
    if let Ok(d) = o.cast::<PyDict>() {
        return Some(Value::Dictionary(d.iter().filter_map(|(k, v)| Some((k.str().ok()?.to_string(), from_py(&v)?))).collect()));
    }
    if o.is_instance_of::<PyTuple>() || o.is_instance_of::<PyList>() {
        return Some(Value::Array(o.try_iter().ok()?.filter_map(|x| x.ok().and_then(|x| from_py(&x))).collect()));
    }
    None
}

pub fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(|v| v.as_signed_integer().or_else(|| v.as_real().map(|r| r.round() as i64)))
}

pub fn real(v: Option<&Value>) -> Option<f64> {
    v.and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)))
}

/// A UFO bit list as an integer.
pub fn bits(v: Option<&Value>) -> u64 {
    v.and_then(Value::as_array).map_or(0, |a| a.iter().filter_map(|b| b.as_signed_integer()).filter(|b| (0..64).contains(b)).fold(0, |acc, b| acc | 1 << b))
}

/// An integer as a UFO bit list of `count` bits.
pub fn bit_list(v: u64, count: u32) -> Value {
    Value::Array((0..count).filter(|b| v >> b & 1 == 1).map(|b| Value::Integer((b as i64).into())).collect())
}
