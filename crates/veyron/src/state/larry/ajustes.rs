//! O formulário da aba Config: a config da IA vinda do agente (chaves já
//! mascaradas), editada na barra e devolvida no `config_gravar`.
//!
//! O JSON original é guardado inteiro: o que a barra não conhece volta
//! igual, e só os campos do formulário são trocados.

use serde_json::Value;

use super::campo::Campo;

/// Um provedor de modelos como o formulário mostra.
#[derive(Debug, Clone)]
pub struct Provedor {
    pub nome: String,
    /// "api" ou "cli".
    pub tipo: String,
    pub ligado: bool,
    /// A chave como o agente mandou (`••••abcd` ou vazia).
    pub chave_atual: String,
    /// Uma chave nova digitada ou colada (vazia: fica a atual).
    pub chave: Campo,
    /// Os modelos separados por vírgula.
    pub modelos: Campo,
    pub auto: bool,
}

#[derive(Debug, Clone)]
pub struct Ajustes {
    original: Value,
    pub ligado: bool,
    pub escalar: bool,
    pub escalada: Vec<String>,
    pub provedores: Vec<Provedor>,
}

fn texto(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

impl Ajustes {
    pub fn de(v: &Value) -> Ajustes {
        let provedores = v["provedor"]
            .as_array()
            .map(|l| {
                l.iter()
                    .map(|p| {
                        let mut modelos = Campo::novo(2000, false);
                        let lista: Vec<&str> = p["modelos"]
                            .as_array()
                            .map(|m| m.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        modelos.definir(&lista.join(", "));
                        Provedor {
                            nome: texto(&p["nome"]),
                            tipo: texto(&p["tipo"]),
                            ligado: p["ligado"].as_bool().unwrap_or(true),
                            chave_atual: texto(&p["chave"]),
                            chave: Campo::novo(400, true),
                            modelos,
                            auto: p["auto"].as_bool().unwrap_or(false),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ajustes {
            original: v.clone(),
            ligado: v["ligado"].as_bool().unwrap_or(true),
            escalar: v["escalar"].as_bool().unwrap_or(true),
            escalada: v["escalada"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_else(|| vec!["claude".into(), "opencode".into()]),
            provedores,
        }
    }

    /// Liga ou desliga: "ligado", "escalar" ou "prov:<nome>".
    pub fn alternar(&mut self, qual: &str) {
        match qual {
            "ligado" => self.ligado = !self.ligado,
            "escalar" => self.escalar = !self.escalar,
            _ => {
                let nome = qual.strip_prefix("prov:").unwrap_or("");
                if let Some(p) = self.provedor_mut(nome) {
                    p.ligado = !p.ligado;
                }
            }
        }
    }

    pub fn inverter_escalada(&mut self) {
        self.escalada.reverse();
    }

    pub fn provedor_mut(&mut self, nome: &str) -> Option<&mut Provedor> {
        self.provedores.iter_mut().find(|p| p.nome == nome)
    }

    /// O que vai no `config_gravar`.
    pub fn para_json(&self) -> Value {
        let mut v = self.original.clone();
        if !v.is_object() {
            v = Value::Object(serde_json::Map::new());
        }
        v["ligado"] = self.ligado.into();
        v["escalar"] = self.escalar.into();
        v["escalada"] = self.escalada.clone().into();
        let originais = self.original["provedor"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let provedores: Vec<Value> = self
            .provedores
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut o = originais
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                if !o.is_object() {
                    o = serde_json::json!({});
                }
                o["ligado"] = p.ligado.into();
                let nova = p.chave.texto().trim();
                o["chave"] = if nova.is_empty() {
                    p.chave_atual.clone()
                } else {
                    nova.to_string()
                }
                .into();
                let modelos: Vec<String> = p
                    .modelos
                    .texto()
                    .split(',')
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .collect();
                o["modelos"] = modelos.into();
                o
            })
            .collect();
        v["provedor"] = provedores.into();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn exemplo() -> Value {
        json!({
            "ligado": true, "escalar": false, "escalada": ["claude", "opencode"],
            "provedor": [
                {"nome": "openrouter", "tipo": "api", "base_url": "u", "chave": "", "modelos": ["a:free", "b:free"], "auto": false, "ligado": true},
                {"nome": "opencode", "tipo": "cli", "chave": "••••wxyz", "modelos": [], "auto": true, "ligado": false},
                {"nome": "outro", "futuro": 1}
            ],
            "campo_novo": 3
        })
    }

    #[test]
    fn le_a_config() {
        let a = Ajustes::de(&exemplo());
        assert!(a.ligado && !a.escalar);
        assert_eq!(a.escalada, vec!["claude", "opencode"]);
        assert_eq!(a.provedores.len(), 3);
        assert_eq!(a.provedores[0].modelos.texto(), "a:free, b:free");
        assert_eq!(a.provedores[1].chave_atual, "••••wxyz");
        assert!(!a.provedores[1].ligado);
    }

    #[test]
    fn devolve_o_que_nao_conhece() {
        let mut a = Ajustes::de(&exemplo());
        a.alternar("escalar");
        a.alternar("prov:opencode");
        a.inverter_escalada();
        a.provedores[0].chave.definir("sk-nova");
        a.provedores[0].modelos.definir(" x:free ,, y ");
        let v = a.para_json();
        assert_eq!(v["campo_novo"], 3, "campo desconhecido volta igual");
        assert_eq!(v["provedor"][2]["futuro"], 1);
        assert_eq!(v["escalar"], true);
        assert_eq!(v["escalada"], json!(["opencode", "claude"]));
        assert_eq!(v["provedor"][0]["chave"], "sk-nova");
        assert_eq!(v["provedor"][0]["modelos"], json!(["x:free", "y"]));
        assert_eq!(
            v["provedor"][1]["chave"], "••••wxyz",
            "sem chave nova volta a mascarada"
        );
        assert_eq!(v["provedor"][1]["ligado"], true);
    }
}
