use thiserror::Error;

#[derive(Debug, Error)]
pub enum SinaError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("行情接口返回 HTTP {0}")]
    Http(u16),
    #[error("行情数据无法解析：{0}")]
    Decode(String),
    #[error("该股票暂无数据")]
    Empty,
}
