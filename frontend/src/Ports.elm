port module Ports exposing (confirmDelete, deleteConfirmed, gameIn, gameOut, gameStatus, navigate, sandClear, sandSelect)

{-| Everything Elm says to, or hears from, assets/js/app.js. -}

import Json.Encode as E


{-| `replace = True` rewrites the address bar (history.replaceState);
otherwise the browser loads `url`.
-}
port navigate : { url : String, replace : Bool } -> Cmd msg


port confirmDelete : { id : Int, title : String } -> Cmd msg


port deleteConfirmed : (Int -> msg) -> Sub msg


{-| A game socket's JSON frames, and whether it is connected. -}
port gameIn : (E.Value -> msg) -> Sub msg


port gameStatus : (Bool -> msg) -> Sub msg


port gameOut : E.Value -> Cmd msg


port sandSelect : Int -> Cmd msg


port sandClear : () -> Cmd msg
