//! Per-language terminology glossaries, injected into the system prompt.

use std::collections::HashMap;

pub fn glossary(lang: &str) -> HashMap<&'static str, &'static str> {
    let pairs: &[(&str, &str)] = match lang {
        "Russian" => &[
            ("smart contract", "смарт-контракт"),
            ("reentrancy", "реентерабельность"),
            ("gas", "газ"),
            ("blockchain", "блокчейн"),
            ("wallet", "кошелёк"),
            ("private key", "закрытый ключ"),
            ("transaction", "транзакция"),
            ("overflow", "переполнение"),
            ("underflow", "антипереполнение"),
            ("stake", "стейк"),
            ("validator", "валидатор"),
            ("decorator", "декоратор"),
            ("modifier", "модификатор"),
        ],
        "Japanese" => &[
            ("smart contract", "スマートコントラクト"),
            ("reentrancy", "再入可能性"),
            ("gas", "ガス"),
            ("blockchain", "ブロックチェーン"),
            ("wallet", "ウォレット"),
            ("private key", "秘密鍵"),
            ("transaction", "トランザクション"),
            ("overflow", "オーバーフロー"),
            ("underflow", "アンダーフロー"),
            ("stake", "ステーク"),
            ("validator", "バリデーター"),
            ("decorator", "デコレーター"),
            ("modifier", "修飾子"),
        ],
        "Korean" => &[
            ("smart contract", "스마트 컨트랙트"),
            ("reentrancy", "재진입"),
            ("gas", "가스"),
            ("blockchain", "블록체인"),
            ("wallet", "지갑"),
            ("private key", "개인 키"),
            ("transaction", "트랜잭션"),
            ("overflow", "오버플로우"),
            ("underflow", "언더플로우"),
            ("stake", "스테이크"),
            ("validator", "검증인"),
            ("decorator", "데코레이터"),
            ("modifier", "수정자"),
        ],
        "Indonesian" => &[
            ("smart contract", "kontrak pintar"),
            ("reentrancy", "reentrancy"),
            ("gas", "gas"),
            ("blockchain", "blockchain"),
            ("wallet", "dompet"),
            ("private key", "kunci privat"),
            ("transaction", "transaksi"),
            ("overflow", "overflow"),
            ("underflow", "underflow"),
            ("stake", "stake"),
            ("validator", "validator"),
            ("decorator", "dekorator"),
            ("modifier", "modifier"),
        ],
        "Thai" => &[
            ("smart contract", "สัญญาอัจฉริยะ"),
            ("reentrancy", "reentrancy"),
            ("gas", "แก๊ส"),
            ("blockchain", "บล็อกเชน"),
            ("wallet", "กระเป๋าเงิน"),
            ("private key", "กุญแจส่วนตัว"),
            ("transaction", "ธุรกรรม"),
            ("overflow", "โอเวอร์โฟลว์"),
            ("underflow", "อันเดอร์โฟลว์"),
            ("stake", "สเตค"),
            ("validator", "วาลิเดเตอร์"),
            ("decorator", "ดีคอเรเตอร์"),
            ("modifier", "โมดิฟายเออร์"),
        ],
        "Chinese" => &[
            ("smart contract", "智能合约"),
            ("reentrancy", "重入"),
            ("gas", "燃料"),
            ("blockchain", "区块链"),
            ("wallet", "钱包"),
            ("private key", "私钥"),
            ("transaction", "交易"),
            ("overflow", "溢出"),
            ("underflow", "下溢"),
            ("stake", "质押"),
            ("validator", "验证者"),
            ("decorator", "装饰器"),
            ("modifier", "修饰器"),
        ],
        _ => &[],
    };
    pairs.iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_terms() {
        let g = glossary("Chinese");
        assert_eq!(g["smart contract"], "智能合约");
        assert_eq!(g["private key"], "私钥");
    }

    #[test]
    fn unknown_lang_empty() {
        assert!(glossary("Klingon").is_empty());
    }
}
