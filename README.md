# APT but Store

Uma loja visual de aplicativos Linux baseada no gerenciador de pacotes APT, escrita em Rust com `egui`.

## Recursos

- Pesquisa inteligente no catalogo externo, sem depender do cache local do APT
- Suporte a nomes, descricoes, categorias, aliases e palavras-chave
- Catalogo externo embutido como fallback; a loja nao consulta `apt-cache`
- Pacotes podem declarar `apt`, `flatpak` ou `snap` no campo `source`
- A loja funciona em sistemas sem APT: fontes APT ficam desativadas e fontes `download`, `direct` ou `store` podem abrir URLs sem um gerenciador de pacotes

## Uso sem APT

O APT but Store pode iniciar, listar o catalogo e pesquisar aplicativos em qualquer
Linux com suporte grafico. O gerenciador APT nao precisa estar instalado. Ao usar um
aplicativo declarado com `"source": "apt"`, o botao sera desativado automaticamente
quando `apt-get`, `dpkg-query` ou `pkexec` nao estiverem disponiveis.

Aplicativos disponiveis sem APT podem usar:

```json
{"name":"app","display_name":"Aplicativo","source":"download","url":"https://example.com/app"}
```

## Pacotes diretos independentes

Pacotes `direct` sao baixados sem apt, dpkg, Flatpak ou Snap. A loja grava o arquivo
em `~/.local/share/aptbutstore/direct/<pacote>`, verifica o SHA-256 opcional e aplica
permissao executavel. O formato aceita AppImages ou executaveis portaveis:

```json
{
  "name": "meu-app",
  "display_name": "Meu App",
  "description": "Aplicativo portavel",
  "category": "Utilidades",
  "icon": "store/icons/package.svg",
  "source": "direct",
  "url": "store/packages/meu-app.AppImage",
  "filename": "Meu-App.AppImage",
  "executable": "Meu-App.AppImage",
  "sha256": "hash-opcional"
}
```

Arquivos relativos em `url` sao carregados pelo GitHub raw. Remover o pacote elimina
somente sua pasta em `~/.local/share/aptbutstore/direct/`.
- Deteccao de pacotes instalados
- Instalacao e remocao via `pkexec`
- Integracao com o manifesto do repositorio [aptbutstore](https://github.com/agora-nao01/aptbutstore)
- Suporte a icones locais e remotos
- Interface responsiva em Rust

## Formato do manifesto externo

O aplicativo procura, em `main` e `master`, por `index.json`, `apps.json` ou `packages.json`.
Os arquivos podem ser uma lista:

```json
[
  {
    "name": "firefox",
    "display_name": "Firefox",
    "description": "Navegador web",
    "category": "Internet",
    "icon": "store/icons/firefox.png"
  }
]
```

Tambem aceita:

```json
{"apps": [{"package": "neovim", "description": "Editor de texto"}]}
```

Icones relativos sao resolvidos em `raw.githubusercontent.com/agora-nao01/aptbutstore/main/`.

## Catalogo externo

O repositorio fornece um catalogo em [`store/index.json`](store/index.json) e os icones
em [`store/icons/`](store/icons/). O formato pode ser consumido diretamente pela loja:

```json
{
  "name": "firefox",
  "display_name": "Firefox",
  "description": "Navegador web",
  "category": "Internet",
  "icon": "icons/firefox.png"
}
```

## Executar

```bash
cargo run --release
```
