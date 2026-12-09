module Lists where

squares :: [Int]
squares = [x * x | x <- [1 .. 10]]

pythagorean :: Int -> [(Int, Int, Int)]
pythagorean n =
  [ (a, b, c)
  | c <- [1 .. n]
  , b <- [1 .. c]
  , a <- [1 .. b]
  , a * a + b * b == c * c
  ]

evens :: [Int] -> [Int]
evens xs = [x | x <- xs, even x]

pairs :: [a] -> [(a, a)]
pairs xs = zip xs (tail xs)

chunks :: Int -> [a] -> [[a]]
chunks _ [] = []
chunks n xs = take n xs : chunks n (drop n xs)

primes :: [Int]
primes = sieve [2 ..]
  where
    sieve (p : rest) = p : sieve [q | q <- rest, q `mod` p /= 0]
    sieve [] = []

fizzbuzz :: Int -> String
fizzbuzz n
  | n `mod` 15 == 0 = "FizzBuzz"
  | n `mod` 3 == 0 = "Fizz"
  | n `mod` 5 == 0 = "Buzz"
  | otherwise = show n

main :: IO ()
main = mapM_ (putStrLn . fizzbuzz) [1 .. 20]
