module Text.Escape where

import Data.Char (toUpper, isSpace, ord, chr)

banner :: String
banner = "=== \"Report\" ===\n"

tab :: Char
tab = '\t'

quote :: Char
quote = '\''

shout :: String -> String
shout = map toUpper

trim :: String -> String
trim = f . f
  where
    f = reverse . dropWhile isSpace

caesar :: Int -> String -> String
caesar n = map shift
  where
    shift c
      | c >= 'a' && c <= 'z' = rotate 'a' c
      | c >= 'A' && c <= 'Z' = rotate 'A' c
      | otherwise = c
    rotate base c = chr (ord base + (ord c - ord base + n) `mod` 26)

multiline :: String
multiline = "first line \
            \second line"

unicodeText :: String
unicodeText = "caf\233 \x41 \1234"
