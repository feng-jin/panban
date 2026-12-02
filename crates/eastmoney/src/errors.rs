use thiserror::Error;

#[derive(Debug, Error)]
pub enum EastmoneyError {
    #[error("网络请求失败：{0}")]
    Network(String),
    #[error("行情接口返回 HTTP {0}")]
    Http(u16),
    #[error("行情数据无法解析：{0}")]
    Decode(String),
    #[error("行情接口返回错误码 rc={0}")]
    ApiCode(i32),
    #[error("该股票暂无数据")]
    Empty,
    #[error("请求过于频繁，请稍后再试")]
    RateLimited,
}
