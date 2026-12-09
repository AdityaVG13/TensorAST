module Data.Inventory
  ( Item (..)
  , Inventory
  , emptyInventory
  , addItem
  , removeItem
  , totalValue
  ) where

import qualified Data.Map.Strict as Map
import Data.List (sortOn, foldl')
import Data.Maybe (fromMaybe)
import Control.Monad (forM_, when)

-- | A single stock item.
data Item = Item
  { itemName  :: String
  , itemPrice :: Double
  , itemCount :: Int
  } deriving (Show, Eq)

type Inventory = Map.Map String Item

emptyInventory :: Inventory
emptyInventory = Map.empty

addItem :: Item -> Inventory -> Inventory
addItem item = Map.insertWith merge (itemName item) item
  where
    merge new old = old { itemCount = itemCount old + itemCount new }

removeItem :: String -> Inventory -> Inventory
removeItem = Map.delete

totalValue :: Inventory -> Double
totalValue inv = foldl' step 0 (Map.elems inv)
  where
    step acc i = acc + itemPrice i * fromIntegral (itemCount i)

report :: Inventory -> IO ()
report inv = do
  let items = sortOn itemName (Map.elems inv)
  forM_ items $ \i ->
    putStrLn (itemName i ++ ": " ++ show (itemCount i))
  when (null items) $
    putStrLn "empty"
