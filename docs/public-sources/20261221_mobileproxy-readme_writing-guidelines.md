# README の書き方

閲覧日: 2026-12-21。

| 記号 | 分かったこと | 資料 |
|---|---|---|
| R1 | README は、何をするものか、なぜ役に立つか、どう始めるか、どこで助けを得るか、誰が保守するかを書く。使い始めるのに要ることだけに絞り、長い文書は別に置く。リポジトリの中へは相対リンクを使う | [GitHub Docs: About READMEs](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/customizing-your-repository/about-readmes) |
| R2 | 順番は、名前、短い説明(120 文字未満)、詳しい説明、目次(100 行以上なら必須)、安全、背景、インストール、使い方、そのほか、謝辞、コントリビュート、ライセンス(必須で最後)。手動で入れる依存は明記する。リンク切れは不可 | [Standard Readme の仕様](https://github.com/RichardLitt/standard-readme/blob/main/spec.md) |
| R3 | 使用例を多く載せ、できれば出力も見せる。特定の環境でしか動かないなら、要件の節を作る。テストの動かし方を書く。開発の状態を上の方に書く | [Make a README](https://www.makeareadme.com/) |

## この README での使い方

- 最初の画面で「何か」「本当に動くか」「自分の環境で使えるか」が分かるように、説明、出力つきの例、特徴、状態の順に置いた(R1〜R3)。
- 確かめていないことを、状態の表に並べて書いた(R3)。
- 常駐の手順と、使う側の詳しい説明は、別の文書に分けた(R1)。
- 「安全に使うために」は、読む人が先に試せるように、使い方の後に置いた。R2 の順番とは違う。
