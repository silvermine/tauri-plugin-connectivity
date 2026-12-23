//! The "not known yet" answers that Rust, the guest-js binding and the iOS
//! plugin share, and the errors that native rejections map to.

/// The code of a native rejection that means the platform has not reported a
/// network path yet. The iOS plugin rejects with it.
#[cfg(any(mobile, test))]
const NOT_YET_KNOWN_CODE: &str = "NOT_YET_KNOWN";

/// Returns whether a native rejection with `code` means that the platform has
/// not reported a network path yet.
#[cfg(any(mobile, test))]
fn is_not_yet_known_code(code: Option<&str>) -> bool {
   code == Some(NOT_YET_KNOWN_CODE)
}

/// Returns the error of a native connection status query that was rejected
/// with `code` and `message`.
#[cfg(any(mobile, test))]
pub(crate) fn status_error(code: Option<&str>, message: String) -> crate::Error {
   if is_not_yet_known_code(code) {
      return crate::Error::NotYetKnown;
   }

   crate::Error::DetectionFailed {
      message,
      code: None,
   }
}

/// Returns the error of a native supported connection types query that was
/// rejected with `code` and `message`.
#[cfg(any(mobile, test))]
pub(crate) fn supported_types_error(code: Option<&str>, message: String) -> crate::Error {
   if is_not_yet_known_code(code) {
      return crate::Error::SupportedConnectionTypesNotYetKnown;
   }

   crate::Error::SupportedConnectionTypesDetectionFailed {
      message,
      code: None,
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::Error;
   use rstest::rstest;

   const GUEST_JS: &str = include_str!("../guest-js/index.ts");
   const IOS_PLUGIN: &str = include_str!("../ios/Sources/ConnectivityPlugin.swift");

   type ErrorOfRejection = fn(Option<&str>, String) -> Error;

   #[rstest]
   #[case::not_yet_known(Some("NOT_YET_KNOWN"), true)]
   #[case::no_code(None, false)]
   #[case::other_code(Some("UNAVAILABLE"), false)]
   #[case::different_case(Some("not_yet_known"), false)]
   #[case::empty(Some(""), false)]
   fn recognizes_only_the_not_yet_known_code(#[case] code: Option<&str>, #[case] expected: bool) {
      assert_eq!(is_not_yet_known_code(code), expected);
   }

   #[rstest]
   #[case::status_not_yet_known(status_error, Some("NOT_YET_KNOWN"), Error::NotYetKnown)]
   #[case::status_no_code(
      status_error,
      None,
      Error::DetectionFailed {
         message: String::from("rejected"),
         code: None,
      }
   )]
   #[case::supported_types_not_yet_known(
      supported_types_error,
      Some("NOT_YET_KNOWN"),
      Error::SupportedConnectionTypesNotYetKnown
   )]
   #[case::supported_types_no_code(
      supported_types_error,
      None,
      Error::SupportedConnectionTypesDetectionFailed {
         message: String::from("rejected"),
         code: None,
      }
   )]
   fn maps_a_native_rejection_to_the_error_of_its_query(
      #[case] error_of: ErrorOfRejection,
      #[case] code: Option<&str>,
      #[case] expected: Error,
   ) {
      let error = error_of(code, String::from("rejected"));

      // `Error` does not implement `PartialEq`.
      assert_eq!(format!("{error:?}"), format!("{expected:?}"));
   }

   #[rstest]
   #[case::status(Error::NotYetKnown)]
   #[case::supported_connection_types(Error::SupportedConnectionTypesNotYetKnown)]
   fn the_guest_js_recognizes_each_not_yet_known_text(#[case] error: Error) {
      assert!(GUEST_JS.contains(&format!("'{error}'")));
   }

   #[rstest]
   #[case::status(Error::NotYetKnown)]
   #[case::supported_connection_types(Error::SupportedConnectionTypesNotYetKnown)]
   fn the_ios_plugin_rejects_with_each_not_yet_known_text(#[case] error: Error) {
      assert!(IOS_PLUGIN.contains(&format!("\"{error}\"")));
   }

   #[test]
   fn the_ios_plugin_rejects_with_the_not_yet_known_code() {
      assert!(IOS_PLUGIN.contains(&format!("notYetKnownCode = \"{NOT_YET_KNOWN_CODE}\"")));
   }

   #[rstest]
   #[case::status("statusNotYetKnownMessage")]
   #[case::supported_connection_types("supportedTypesNotYetKnownMessage")]
   fn the_ios_plugin_rejects_each_query_with_the_not_yet_known_code(#[case] message: &str) {
      assert!(IOS_PLUGIN.contains(&format!(
         "invoke.reject(Self.{message}, code: Self.notYetKnownCode)"
      )));
   }
}
