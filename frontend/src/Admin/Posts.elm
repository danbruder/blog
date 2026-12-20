module Admin.Posts exposing (Model, Msg, init, subscriptions, update, view)

import Admin.Post as Post exposing (Post)
import Api
import Html exposing (Html, a, button, div, span, text)
import Html.Attributes exposing (class, href)
import Html.Events exposing (onClick)
import Json.Decode as D
import Json.Encode as E
import Ports
import Ui


type alias Model =
    { posts : Maybe (List Post)
    , error : Maybe String
    }


type Msg
    = Loaded (Result Api.Error (List Post))
    | AskDelete Post
    | DeleteConfirmed Int
    | Deleted (Result Api.Error Bool)
    | NewPost


init : ( Model, Cmd Msg )
init =
    ( { posts = Nothing, error = Nothing }, load )


load : Cmd Msg
load =
    Api.call "listPosts" (E.object []) (D.list Post.decoder) Loaded


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        Loaded (Ok posts) ->
            ( { model | posts = Just posts, error = Nothing }, Cmd.none )

        Loaded (Err e) ->
            ( { model | error = Just (Api.errorText e) }, Cmd.none )

        AskDelete post ->
            ( model, Ports.confirmDelete { id = post.id, title = post.title } )

        DeleteConfirmed id ->
            ( model, Api.call "deletePost" (E.object [ ( "id", E.int id ) ]) (D.field "deleted" D.bool) Deleted )

        Deleted (Ok _) ->
            ( model, load )

        Deleted (Err e) ->
            ( { model | error = Just (Api.errorText e) }, Cmd.none )

        NewPost ->
            ( model, Ports.navigate { url = "/admin/posts/new", replace = False } )


subscriptions : Model -> Sub Msg
subscriptions _ =
    Ports.deleteConfirmed DeleteConfirmed


view : Model -> Html Msg
view model =
    div [ class "mx-auto max-w-3xl" ]
        [ Ui.adminHeader "Posts" [ ( "/admin/viewers", "Viewers" ), ( "/admin/analytics", "Analytics" ) ] (Just ( "New post", NewPost ))
        , case model.error of
            Just e ->
                div [ class "mb-6 border border-signal p-3 text-[13px] text-signal" ] [ text e ]

            Nothing ->
                text ""
        , case model.posts of
            Nothing ->
                div [ class "text-[13px] text-ink-3" ] [ text "Loading…" ]

            Just posts ->
                div [ class "divide-y divide-rule" ] (List.map row posts)
        ]


row : Post -> Html Msg
row post =
    div [ class "flex items-center justify-between gap-4 py-4" ]
        [ div []
            [ div [ class "flex items-center gap-2" ]
                [ span
                    [ class "border px-2 py-0.5 text-[11px] uppercase tracking-[0.04em]"
                    , class
                        (if post.published then
                            "border-ink text-ink"

                         else
                            "border-rule text-ink-3"
                        )
                    ]
                    [ text
                        (if post.published then
                            "published"

                         else
                            "draft"
                        )
                    ]
                , span [ class "border border-rule px-2 py-0.5 text-[11px] uppercase tracking-[0.04em] text-ink-3" ] [ text post.kind ]
                , span [ class "text-[17px] text-ink" ] [ text post.title ]
                ]
            , div [ class "mt-1 text-[13px] text-ink-3" ]
                [ text post.path
                , if post.publishedAt /= "" then
                    span [] [ text (" · " ++ Post.longDate post.publishedAt) ]

                  else
                    text ""
                ]
            ]
        , div [ class "flex shrink-0 items-center gap-3" ]
            [ a [ href ("/admin/posts/" ++ String.fromInt post.id ++ "/edit"), class "text-[13px] text-ink !shadow-[inset_0_-1px_0_var(--color-rule)] hover:!bg-lime hover:!text-on-lime" ] [ text "Edit" ]
            , button [ onClick (AskDelete post), class "text-[13px] text-signal !shadow-[inset_0_-1px_0_var(--color-rule)]" ] [ text "Delete" ]
            ]
        ]
