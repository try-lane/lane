#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("unknown action: {0}")]
    UnknownAction(String),
    #[error("permission denied: {0}")]
    Denied(String),
    #[error("invalid arguments: {0}")]
    BadArgs(String),
    #[error("{0}")]
    Msg(String),
    #[error("{}", format_net(.0))]
    Net(#[from] reqwest::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("data error: {0}")]
    Json(#[from] serde_json::Error),
}

fn format_net(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "Превышено время ожидания сети".into();
    }
    if e.is_connect() {
        return "Не удалось подключиться к серверу".into();
    }
    if let Some(s) = e.status() {
        return match s.as_u16() {
            404 => "Ресурс не найден на сервере (404)".into(),
            429 => "Слишком много запросов к серверу, попробуйте позже".into(),
            c if c >= 500 => format!("Сервер временно недоступен ({c})"),
            c => format!("Сервер ответил ошибкой ({c})"),
        };
    }
    "Ошибка сети — проверьте подключение к интернету".into()
}

impl CoreError {
    pub fn msg(s: impl Into<String>) -> Self {
        Self::Msg(s.into())
    }
}
