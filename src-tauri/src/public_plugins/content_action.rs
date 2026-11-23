//! Shared bounded content messages and logical retirement, independent of UI ownership.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContentActionError {
    InvalidRequest,
    Busy,
    Expired,
    Cancelled,
    Timeout,
    InvalidResponse,
    Failed,
    Unavailable,
}
pub(crate) use super::content_json::valid_json;

impl From<super::panel_action::PanelActionError> for ContentActionError {
    fn from(error: super::panel_action::PanelActionError) -> Self {
        use super::panel_action::PanelActionError as P;
        match error {
            P::InvalidPanelRequestError => Self::InvalidRequest,
            P::PanelRequestBusyError => Self::Busy,
            P::ExpiredPanelSession => Self::Expired,
            P::PanelRequestCancelledError => Self::Cancelled,
            P::PanelRequestTimeoutError => Self::Timeout,
            P::InvalidPanelResponseError => Self::InvalidResponse,
            P::PanelRequestFailedError => Self::Failed,
            P::PanelRequestUnavailableError => Self::Unavailable,
        }
    }
}
impl From<ContentActionError> for super::panel_action::PanelActionError {
    fn from(error: ContentActionError) -> Self {
        use ContentActionError as E;
        match error {
            E::InvalidRequest => Self::InvalidPanelRequestError,
            E::Busy => Self::PanelRequestBusyError,
            E::Expired => Self::ExpiredPanelSession,
            E::Cancelled => Self::PanelRequestCancelledError,
            E::Timeout => Self::PanelRequestTimeoutError,
            E::InvalidResponse => Self::InvalidPanelResponseError,
            E::Failed => Self::PanelRequestFailedError,
            E::Unavailable => Self::PanelRequestUnavailableError,
        }
    }
}
