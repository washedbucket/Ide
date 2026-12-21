# Cascade IDE

[English](#cascade-ide) · [Türkçe](#türkçe) · [Español](#español) · [Русский](#русский) · [中文](#中文) · [日本語](#日本語)

Cascade IDE is a fast, lightweight, local-first code editor. It uses a Rust backend with a Tauri desktop shell. The editor component is Cascade's own (`ui/cascade-editor/`), with no outside editor library. Language intelligence comes from Cascade IDE's own Rust engine and runs in-process. Every language the engine knows works without installing anything, and `cascade-ide lsp` serves the same engine to other editors as a language server. A language server already installed on the computer is used as well. There are no cloud features and no telemetry.

The full description is in [editor/README.md](editor/README.md). The source is the documentation: every file starts with a comment that says what it does.

## Programs and downloads

- `cascade-ide`: the desktop editor.
- `cascade-ide-cli`: the editor in a terminal.

Built for Windows, macOS, Linux, FreeBSD, NetBSD and OpenBSD. Releases: <https://github.com/washedbucket/Ide/releases>. Website: <https://cascade-rs.com>.

License: BSD 3-Clause, see [LICENSE.md](LICENSE.md).

---

## Türkçe

### Cascade IDE

Cascade IDE, hızlı, hafif ve yerel öncelikli bir kod editörüdür. Tauri masaüstü kabuğuyla birlikte bir Rust arka ucu kullanır. Editör bileşeni Cascade'in kendi bileşenidir (`ui/cascade-editor/`); dışarıdan bir editör kütüphanesi kullanılmaz. Dil zekâsı Cascade IDE'nin kendi Rust motorundan gelir ve süreç içinde çalışır. Motorun tanıdığı her dil, hiçbir şey kurmadan çalışır; `cascade-ide lsp` ise aynı motoru diğer editörlere dil sunucusu olarak sunar. Bilgisayarda zaten kurulu bir dil sunucusu varsa o da kullanılır. Bulut özellikleri ve telemetri yoktur.

Tam açıklama [editor/README.md](editor/README.md) dosyasındadır. Kaynak kod belgelendirmedir: her dosya ne yaptığını anlatan bir yorumla başlar.

### Programlar ve indirmeler

- `cascade-ide`: masaüstü editörü.
- `cascade-ide-cli`: terminalde çalışan editör.

Windows, macOS, Linux, FreeBSD, NetBSD ve OpenBSD için derlenir. Sürümler: <https://github.com/washedbucket/Ide/releases>. Web sitesi: <https://cascade-rs.com>.

Lisans: BSD 3-Clause, bkz. [LICENSE.md](LICENSE.md).

---

## Español

### Cascade IDE

Cascade IDE es un editor de código rápido, ligero y local. Usa un backend en Rust con una capa de escritorio de Tauri. El componente de edición es propio de Cascade (`ui/cascade-editor/`), sin ninguna biblioteca de editor externa. La inteligencia de lenguaje procede del motor en Rust de Cascade IDE y se ejecuta en el mismo proceso. Todos los lenguajes que conoce el motor funcionan sin instalar nada, y `cascade-ide lsp` sirve ese mismo motor a otros editores como servidor de lenguaje. También se usa cualquier servidor de lenguaje que ya esté instalado en el equipo. No hay funciones en la nube ni telemetría.

La descripción completa está en [editor/README.md](editor/README.md). El código fuente es la documentación: cada archivo empieza con un comentario que explica lo que hace.

### Programas y descargas

- `cascade-ide`: el editor de escritorio.
- `cascade-ide-cli`: el editor en una terminal.

Compilado para Windows, macOS, Linux, FreeBSD, NetBSD y OpenBSD. Versiones: <https://github.com/washedbucket/Ide/releases>. Sitio web: <https://cascade-rs.com>.

Licencia: BSD 3-Clause, véase [LICENSE.md](LICENSE.md).

---

## Русский

### Cascade IDE

Cascade IDE — быстрый, лёгкий редактор кода с приоритетом локальной работы. Бэкенд написан на Rust, оболочка рабочего стола — на Tauri. Компонент редактора собственный, из Cascade (`ui/cascade-editor/`), без сторонних библиотек редактора. Языковой анализ предоставляет собственный движок Cascade IDE на Rust, который работает в том же процессе. Все языки, которые знает движок, работают без установки чего-либо; команда `cascade-ide lsp` отдаёт тот же движок другим редакторам как языковой сервер. Также используется языковой сервер, уже установленный на компьютере. Облачных функций и телеметрии нет.

Полное описание находится в [editor/README.md](editor/README.md). Исходный код является документацией: каждый файл начинается с комментария, который объясняет, что он делает.

### Программы и загрузки

- `cascade-ide`: настольный редактор.
- `cascade-ide-cli`: редактор в терминале.

Собирается для Windows, macOS, Linux, FreeBSD, NetBSD и OpenBSD. Релизы: <https://github.com/washedbucket/Ide/releases>. Сайт: <https://cascade-rs.com>.

Лицензия: BSD 3-Clause, см. [LICENSE.md](LICENSE.md).

---

## 中文

### Cascade IDE

Cascade IDE 是一款快速、轻量、以本地为优先的代码编辑器。它使用 Rust 后端和 Tauri 桌面外壳。编辑器组件是 Cascade 自己的（`ui/cascade-editor/`），不使用任何外部编辑器库。语言智能功能来自 Cascade IDE 自研的 Rust 引擎，并在进程内运行。引擎支持的每种语言都无需安装即可使用；`cascade-ide lsp` 则将同一引擎作为语言服务器提供给其他编辑器。计算机上已安装的语言服务器也会被使用。没有云端功能，也没有遥测。

完整说明见 [editor/README.md](editor/README.md)。源代码即文档：每个文件开头都有一段注释，说明该文件的用途。

### 程序与下载

- `cascade-ide`：桌面编辑器。
- `cascade-ide-cli`：终端中的编辑器。

支持 Windows、macOS、Linux、FreeBSD、NetBSD 和 OpenBSD。发布版本：<https://github.com/washedbucket/Ide/releases>。网站：<https://cascade-rs.com>。

许可证：BSD 3-Clause，见 [LICENSE.md](LICENSE.md)。

---

## 日本語

### Cascade IDE

Cascade IDE は、高速で軽量、ローカルファーストのコードエディターです。バックエンドは Rust、デスクトップのシェルは Tauri です。エディターのコンポーネントは Cascade 独自のもの（`ui/cascade-editor/`）で、外部のエディターライブラリは使っていません。言語機能は Cascade IDE 独自の Rust エンジンから提供され、プロセス内で動作します。エンジンが対応するすべての言語は、何もインストールせずに使えます。`cascade-ide lsp` を使うと、同じエンジンを言語サーバーとして他のエディターに提供できます。コンピューターにすでにインストールされている言語サーバーも利用されます。クラウド機能とテレメトリーはありません。

詳しい説明は [editor/README.md](editor/README.md) にあります。ソースコードがそのままドキュメントです。すべてのファイルは、そのファイルの役割を説明するコメントで始まります。

### プログラムとダウンロード

- `cascade-ide`：デスクトップエディター。
- `cascade-ide-cli`：ターミナルで動くエディター。

Windows、macOS、Linux、FreeBSD、NetBSD、OpenBSD 向けにビルドできます。リリース：<https://github.com/washedbucket/Ide/releases>。ウェブサイト：<https://cascade-rs.com>。

ライセンス：BSD 3-Clause。詳細は [LICENSE.md](LICENSE.md) を参照してください。
