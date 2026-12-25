use rusqlite::Result;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(crate) struct Named<T>(pub T);

impl<T: Serialize> ToSql for Named<T> {
    fn to_sql(&self) -> Result<ToSqlOutput<'_>> {
        match serde_json::to_value(&self.0) {
            Ok(Value::String(name)) => Ok(name.into()),
            Ok(Value::Null) => Ok(rusqlite::types::Null.into()),
            _ => Err(rusqlite::Error::ToSqlConversionFailure(
                "the choice has no name".into(),
            )),
        }
    }
}

impl<T: DeserializeOwned + Default> FromSql for Named<T> {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let name = match value {
            ValueRef::Null => return Ok(Self(T::default())),
            ValueRef::Text(_) => Value::from(value.as_str()?),
            _ => return Err(FromSqlError::InvalidType),
        };
        Ok(Self(serde_json::from_value(name).unwrap_or_default()))
    }
}
