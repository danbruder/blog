module Admin.Post exposing (Post, decoder, longDate)

import Json.Decode as D


type alias Post =
    { id : Int
    , title : String
    , slug : String
    , body : String
    , kind : String
    , published : Bool
    , category : String
    , tags : String
    , publishedAt : String
    , path : String
    }


decoder : D.Decoder Post
decoder =
    D.map8
        (\id title slug body kind published category tags ->
            { id = id, title = title, slug = slug, body = body, kind = kind, published = published, category = category, tags = tags, publishedAt = "", path = "" }
        )
        (D.field "id" D.int)
        (D.field "title" D.string)
        (D.field "slug" D.string)
        (D.field "body" D.string)
        (D.field "kind" D.string)
        (D.field "published" D.bool)
        (D.field "category" (D.nullable D.string) |> D.map (Maybe.withDefault ""))
        (D.field "tags" (D.nullable D.string) |> D.map (Maybe.withDefault ""))
        |> D.andThen
            (\p ->
                D.map2 (\at path -> { p | publishedAt = at, path = path })
                    (D.field "published_at" (D.nullable D.string) |> D.map (Maybe.withDefault ""))
                    (D.field "path" D.string)
            )


months : List String
months =
    [ "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December" ]


{-| "2026-01-02" -> "January 2, 2026" -}
longDate : String -> String
longDate iso =
    case String.split "-" iso |> List.map String.toInt of
        [ Just y, Just m, Just d ] ->
            (months |> List.drop (m - 1) |> List.head |> Maybe.withDefault "")
                ++ " "
                ++ String.fromInt d
                ++ ", "
                ++ String.fromInt y

        _ ->
            iso
