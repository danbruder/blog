module Main exposing (main)

{-| One Elm app for the pages that are apps rather than documents: the
admin (posts, editor, viewers, analytics) and the two games. Which page
is in the flags; the server renders the shell (templates/admin.html,
templates/game.html).
-}

import Admin.Analytics as Analytics
import Admin.Editor as Editor
import Admin.Posts as Posts
import Admin.Viewers as Viewers
import Browser
import Games.Sand as Sand
import Games.Snake as Snake
import Html exposing (Html, text)
import Json.Decode as D


type alias Flags =
    { page : String, id : Int, search : String, today : String }


flagsDecoder : D.Decoder Flags
flagsDecoder =
    D.map4 Flags
        (D.field "page" D.string)
        (D.oneOf [ D.field "id" D.int, D.succeed 0 ])
        (D.oneOf [ D.field "search" D.string, D.succeed "" ])
        (D.oneOf [ D.field "today" D.string, D.succeed "" ])


type Model
    = PostsPage Posts.Model
    | EditorPage Editor.Model
    | ViewersPage Viewers.Model
    | AnalyticsPage Analytics.Model
    | SnakePage Snake.Model
    | SandPage Sand.Model
    | Unknown String


type Msg
    = PostsMsg Posts.Msg
    | EditorMsg Editor.Msg
    | ViewersMsg Viewers.Msg
    | AnalyticsMsg Analytics.Msg
    | SnakeMsg Snake.Msg
    | SandMsg Sand.Msg


main : Program D.Value Model Msg
main =
    Browser.element { init = init, update = update, subscriptions = subscriptions, view = view }


wrap : (m -> Model) -> (msg -> Msg) -> ( m, Cmd msg ) -> ( Model, Cmd Msg )
wrap toModel toMsg ( m, cmd ) =
    ( toModel m, Cmd.map toMsg cmd )


init : D.Value -> ( Model, Cmd Msg )
init value =
    case D.decodeValue flagsDecoder value of
        Err e ->
            ( Unknown (D.errorToString e), Cmd.none )

        Ok flags ->
            case flags.page of
                "posts" ->
                    wrap PostsPage PostsMsg Posts.init

                "new" ->
                    wrap EditorPage EditorMsg (Editor.init 0 flags.today)

                "edit" ->
                    wrap EditorPage EditorMsg (Editor.init flags.id flags.today)

                "viewers" ->
                    wrap ViewersPage ViewersMsg Viewers.init

                "analytics" ->
                    wrap AnalyticsPage AnalyticsMsg (Analytics.init flags.search)

                "snake" ->
                    wrap SnakePage SnakeMsg Snake.init

                "sand" ->
                    wrap SandPage SandMsg Sand.init

                other ->
                    ( Unknown other, Cmd.none )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case ( msg, model ) of
        ( PostsMsg m, PostsPage p ) ->
            wrap PostsPage PostsMsg (Posts.update m p)

        ( EditorMsg m, EditorPage p ) ->
            wrap EditorPage EditorMsg (Editor.update m p)

        ( ViewersMsg m, ViewersPage p ) ->
            wrap ViewersPage ViewersMsg (Viewers.update m p)

        ( AnalyticsMsg m, AnalyticsPage p ) ->
            wrap AnalyticsPage AnalyticsMsg (Analytics.update m p)

        ( SnakeMsg m, SnakePage p ) ->
            wrap SnakePage SnakeMsg (Snake.update m p)

        ( SandMsg m, SandPage p ) ->
            wrap SandPage SandMsg (Sand.update m p)

        _ ->
            ( model, Cmd.none )


subscriptions : Model -> Sub Msg
subscriptions model =
    case model of
        PostsPage p ->
            Sub.map PostsMsg (Posts.subscriptions p)

        EditorPage p ->
            Sub.map EditorMsg (Editor.subscriptions p)

        ViewersPage p ->
            Sub.map ViewersMsg (Viewers.subscriptions p)

        SnakePage p ->
            Sub.map SnakeMsg (Snake.subscriptions p)

        SandPage p ->
            Sub.map SandMsg (Sand.subscriptions p)

        AnalyticsPage _ ->
            Sub.none

        Unknown _ ->
            Sub.none


view : Model -> Html Msg
view model =
    case model of
        PostsPage p ->
            Html.map PostsMsg (Posts.view p)

        EditorPage p ->
            Html.map EditorMsg (Editor.view p)

        ViewersPage p ->
            Html.map ViewersMsg (Viewers.view p)

        AnalyticsPage p ->
            Html.map AnalyticsMsg (Analytics.view p)

        SnakePage p ->
            Html.map SnakeMsg (Snake.view p)

        SandPage p ->
            Html.map SandMsg (Sand.view p)

        Unknown what ->
            text ("Unknown page: " ++ what)
