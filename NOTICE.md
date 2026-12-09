# TensorAST notice

TensorAST is distributed under the [MIT license](LICENSE). Copyright (c) 2026 AdityaVG13.

Language features embed files compiled from separately licensed grammar descriptions. The SDK supplies recipes; installing a grammar does not change its license. Redistributors must carry the applicable grammar licenses and copyright notices in [THIRD-PARTY-GRAMMARS.md](THIRD-PARTY-GRAMMARS.md) with this notice.

The reference runtime, generator, and scanner implementations are not shipped. Differential testing uses an external black-box oracle. In the repository, [docs/architecture/layers.md](docs/architecture/layers.md) and [docs/BENCHMARKS.md](docs/BENCHMARKS.md) document crate boundaries and verification scope; an extracted SDK ships only this notice, the grammar terms, and the crate packages.
