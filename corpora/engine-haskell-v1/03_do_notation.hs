module Main (main) where

import System.IO
import Control.Exception (catch, IOException)

main :: IO ()
main = do
  hSetBuffering stdout NoBuffering
  putStr "Name: "
  name <- getLine
  let greeting = "Hello, " ++ name
      excited = greeting ++ "!"
  putStrLn excited
  contents <- readConfig "app.cfg"
  case contents of
    Nothing -> putStrLn "no config"
    Just cfg -> do
      putStrLn "config loaded"
      mapM_ putStrLn (lines cfg)
  loop 3

readConfig :: FilePath -> IO (Maybe String)
readConfig path = (Just <$> readFile path) `catch` handler
  where
    handler :: IOException -> IO (Maybe String)
    handler _ = return Nothing

loop :: Int -> IO ()
loop 0 = putStrLn "done"
loop n = do
  print n
  loop (n - 1)
