use std::fmt;

use serde::{Serialize, ser::Serializer};

/// Errors that can occur when detecting connectivity information.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
   /// The current platform does not support connection status detection.
   Unsupported,

   /// The platform has not reported a network path yet; a later call can
   /// succeed. This crate returns it only on macOS; the Tauri plugin also
   /// returns it on iOS.
   NotYetKnown,

   /// The platform-specific backend failed while detecting connection status.
   DetectionFailed { message: String, code: Option<i32> },

   /// The current platform cannot enumerate supported connection types.
   SupportedConnectionTypesUnsupported,

   /// The platform has not reported a network path yet; a later call can
   /// succeed. This crate returns it only on macOS; the Tauri plugin also
   /// returns it on iOS.
   SupportedConnectionTypesNotYetKnown,

   /// The platform-specific backend failed while enumerating supported connection types.
   SupportedConnectionTypesDetectionFailed { message: String, code: Option<i32> },
}

impl fmt::Display for Error {
   fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
      match self {
         Self::Unsupported => {
            formatter.write_str("connection status detection is not supported on this platform")
         }
         // The plugin's JavaScript `isNotYetKnown()` matches this text exactly. A
         // plugin test checks that the two are equal.
         Self::NotYetKnown => formatter.write_str("connection status is not known yet"),
         Self::DetectionFailed {
            message,
            code: Some(code),
         } => {
            write!(
               formatter,
               "connection status detection failed with native error code {code}: {message}"
            )
         }
         Self::DetectionFailed {
            message,
            code: None,
         } => {
            write!(formatter, "connection status detection failed: {message}")
         }
         Self::SupportedConnectionTypesUnsupported => formatter
            .write_str("supported connection type detection is not supported on this platform"),
         // The plugin's JavaScript `isNotYetKnown()` matches this text exactly. A
         // plugin test checks that the two are equal.
         Self::SupportedConnectionTypesNotYetKnown => {
            formatter.write_str("supported connection types are not known yet")
         }
         Self::SupportedConnectionTypesDetectionFailed {
            message,
            code: Some(code),
         } => {
            write!(
               formatter,
               "supported connection type detection failed with native error code {code}: {message}"
            )
         }
         Self::SupportedConnectionTypesDetectionFailed {
            message,
            code: None,
         } => {
            write!(
               formatter,
               "supported connection type detection failed: {message}"
            )
         }
      }
   }
}

impl std::error::Error for Error {}

impl Serialize for Error {
   fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
   where
      S: Serializer,
   {
      serializer.serialize_str(self.to_string().as_ref())
   }
}

/// A specialized [`Result`] type for connectivity operations.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(target_os = "windows")]
impl From<windows::core::Error> for Error {
   fn from(value: windows::core::Error) -> Self {
      Self::DetectionFailed {
         message: value.to_string(),
         code: Some(value.code().0),
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use rstest::rstest;

   #[rstest]
   #[case::unsupported(
      Error::Unsupported,
      "connection status detection is not supported on this platform"
   )]
   #[case::not_yet_known(Error::NotYetKnown, "connection status is not known yet")]
   #[case::detection_failed_without_code(
      Error::DetectionFailed {
         message: String::from("backend unavailable"),
         code: None,
      },
      "connection status detection failed: backend unavailable"
   )]
   #[case::supported_connection_types_unsupported(
      Error::SupportedConnectionTypesUnsupported,
      "supported connection type detection is not supported on this platform"
   )]
   #[case::supported_connection_types_not_yet_known(
      Error::SupportedConnectionTypesNotYetKnown,
      "supported connection types are not known yet"
   )]
   #[case::supported_connection_types_detection_failed_without_code(
      Error::SupportedConnectionTypesDetectionFailed {
         message: String::from("backend unavailable"),
         code: None,
      },
      "supported connection type detection failed: backend unavailable"
   )]
   fn error_displays_message(#[case] err: Error, #[case] expected: &str) {
      assert_eq!(err.to_string(), expected);
   }

   #[rstest]
   #[case::unsupported(
      Error::Unsupported,
      "connection status detection is not supported on this platform"
   )]
   #[case::not_yet_known(Error::NotYetKnown, "connection status is not known yet")]
   #[case::detection_failed_with_code(
      Error::DetectionFailed {
         message: String::from("backend unavailable"),
         code: Some(-1),
      },
      "connection status detection failed with native error code -1: backend unavailable"
   )]
   #[case::supported_connection_types_not_yet_known(
      Error::SupportedConnectionTypesNotYetKnown,
      "supported connection types are not known yet"
   )]
   #[case::supported_connection_types_detection_failed_with_code(
      Error::SupportedConnectionTypesDetectionFailed {
         message: String::from("backend unavailable"),
         code: Some(-1),
      },
      "supported connection type detection failed with native error code -1: backend unavailable"
   )]
   fn error_serializes_to_string(#[case] err: Error, #[case] expected: &str) {
      let json = serde_json::to_value(&err).unwrap();

      assert_eq!(json, expected);
   }

   #[cfg(target_os = "windows")]
   #[test]
   fn windows_error_preserves_hresult_code() {
      let err = Error::from(windows::core::Error::from_hresult(windows::core::HRESULT(
         -1,
      )));

      assert!(matches!(err, Error::DetectionFailed { code: Some(-1), .. }));
   }
}
