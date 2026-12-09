//! Parser setup shared by public-facade integration tests.
use tensor_syntax::{Language, LanguageError, Parser};

pub(super) fn try_parser_for(language: &Language) -> Result<Parser, LanguageError> {
    let mut parser = Parser::new();
    parser.set_language(language)?;
    Ok(parser)
}
