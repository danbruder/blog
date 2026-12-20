module Api exposing (Error(..), call, errorText)

{-| `POST /rpc/{method}` with a JSON object; see src/admin.rs. -}

import Dict exposing (Dict)
import Http
import Json.Decode as D
import Json.Encode as E


type Error
    = Invalid (Dict String String)
    | Failed String


errorText : Error -> String
errorText err =
    case err of
        Invalid fields ->
            fields |> Dict.toList |> List.map (\( f, m ) -> f ++ " " ++ m) |> String.join ", "

        Failed msg ->
            msg


call : String -> E.Value -> D.Decoder a -> (Result Error a -> msg) -> Cmd msg
call method body decoder toMsg =
    Http.post
        { url = "/rpc/" ++ method
        , body = Http.jsonBody body
        , expect = Http.expectStringResponse toMsg (handle decoder)
        }


handle : D.Decoder a -> Http.Response String -> Result Error a
handle decoder response =
    case response of
        Http.GoodStatus_ _ body ->
            D.decodeString decoder body |> Result.mapError (D.errorToString >> Failed)

        Http.BadStatus_ meta body ->
            case D.decodeString (D.field "errors" (D.dict D.string)) body of
                Ok fields ->
                    Err (Invalid fields)

                Err _ ->
                    case D.decodeString (D.field "error" D.string) body of
                        Ok msg ->
                            Err
                                (Failed
                                    (if meta.statusCode == 401 then
                                        "You're logged out. Log in again and retry."

                                     else
                                        msg
                                    )
                                )

                        Err _ ->
                            Err (Failed ("Server error (" ++ String.fromInt meta.statusCode ++ ")"))

        Http.Timeout_ ->
            Err (Failed "The server took too long to answer.")

        Http.NetworkError_ ->
            Err (Failed "Couldn't reach the server.")

        Http.BadUrl_ url ->
            Err (Failed ("Bad URL: " ++ url))
