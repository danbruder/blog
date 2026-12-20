module Admin.Viewers exposing (Model, Msg, init, subscriptions, update, view)

import Api
import Html exposing (Html, div, span, text)
import Html.Attributes exposing (class)
import Json.Decode as D
import Json.Encode as E
import Time
import Ui


type alias Page =
    { path : String, count : Int, countries : List ( String, Int ) }


type alias Model =
    { pages : Maybe (List Page), error : Maybe String }


type Msg
    = Tick Time.Posix
    | Loaded (Result Api.Error (List Page))


pageDecoder : D.Decoder Page
pageDecoder =
    D.map3 Page
        (D.field "path" D.string)
        (D.field "count" D.int)
        (D.field "countries" (D.list (D.map2 Tuple.pair (D.index 0 D.string) (D.index 1 D.int))))


load : Cmd Msg
load =
    Api.call "viewers" (E.object []) (D.field "pages" (D.list pageDecoder)) Loaded


init : ( Model, Cmd Msg )
init =
    ( { pages = Nothing, error = Nothing }, load )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        Tick _ ->
            ( model, load )

        Loaded (Ok pages) ->
            ( { model | pages = Just pages, error = Nothing }, Cmd.none )

        Loaded (Err e) ->
            ( { model | error = Just (Api.errorText e) }, Cmd.none )


subscriptions : Model -> Sub Msg
subscriptions _ =
    Time.every 5000 Tick


view : Model -> Html Msg
view model =
    let
        pages =
            Maybe.withDefault [] model.pages

        total =
            List.sum (List.map .count pages)
    in
    div [ class "mx-auto max-w-3xl" ]
        [ Ui.adminHeader "Viewers" [ ( "/admin", "Posts" ), ( "/admin/analytics", "Analytics" ) ] Nothing
        , case model.error of
            Just e ->
                div [ class "mb-6 border border-signal p-3 text-[13px] text-signal" ] [ text e ]

            Nothing ->
                text ""
        , div [ class "mb-8 flex items-center gap-2 text-[13px] text-ink-2" ]
            [ span [ class "inline-block h-2 w-2 bg-lime" ] []
            , span [ class "mark font-semibold" ] [ text (String.fromInt total) ]
            , text (" reading right now across " ++ String.fromInt (List.length pages) ++ " " ++ Ui.plural (List.length pages) "page")
            ]
        , if model.pages == Just [] then
            div [ class "text-[15px] text-ink-3" ] [ text "Nobody's here right now." ]

          else
            text ""
        , div [ class "divide-y divide-rule border-t border-ink" ] (List.map pageRow pages)
        ]


pageRow : Page -> Html Msg
pageRow page =
    div [ class "py-4" ]
        [ div [ class "flex items-baseline justify-between gap-4" ]
            [ span [ class "text-[15px] text-ink" ] [ text page.path ]
            , span [ class "label shrink-0" ] [ text (String.fromInt page.count ++ " " ++ Ui.plural page.count "viewer") ]
            ]
        , div [ class "mt-2.5 flex flex-wrap gap-x-4 gap-y-1.5" ]
            (List.map
                (\( country, n ) ->
                    span [ class "flex items-center gap-1.5 text-[13px] text-ink-2" ]
                        [ span [ class "text-base leading-none" ] [ text (Ui.flag country) ]
                        , text country
                        , span [ class "text-ink-3" ] [ text (String.fromInt n) ]
                        ]
                )
                page.countries
            )
        ]
