/**
 * Luthesca — route table (T4.3).
 *
 * Each route lazily loads its view module (zero-bundler dynamic `import()`),
 * so first paint only needs the shell + api/router modules. Paths are the
 * documented SPA surface from InitialIMPL.md §3.2 / T4.3:
 *
 *   /                    Home dashboard (continue reading + recent)
 *   /library             virtualized catalog grid
 *   /series              series index (series cards, keyset paged)
 *   /series/:id          series detail: hero + ordering works page
 *   /works/:id           work detail (stacked ↔ 2-pane split + chapters)
 *   /reader/:id          reader chrome (?chapter=N)
 *   /collections         collections index
 *   /collections/:id     collection detail
 *   /history             reading history
 *   /likes               liked works (private account state)
 *   /admin               admin console (RBAC guarded)
 *   /settings            settings (theme, reading, cache, account)
 *   /login               sign-in
 *   /setup               one-time admin bootstrap
 *   *                    404
 */

const lazy = (loader, exportName = "render") => async () => {
  const module = await loader();
  const render = module[exportName] ?? module.render;
  if (typeof render !== "function") {
    throw new Error(`route view ${exportName} is missing`);
  }
  return { render };
};

export const ROUTES = [
  {
    name: "home",
    path: "/",
    title: "Home",
    view: lazy(() => import("../views/home.js"), "renderHome"),
  },
  {
    name: "library",
    path: "/library",
    title: "Library",
    view: lazy(() => import("../views/library.js"), "renderLibrary"),
  },
  {
    name: "series-index",
    path: "/series",
    title: "Series",
    view: lazy(() => import("../views/series_index.js"), "renderSeriesIndex"),
  },
  {
    name: "series",
    path: "/series/:id",
    title: "Series",
    view: lazy(() => import("../views/series_detail.js"), "renderSeriesDetail"),
  },
  {
    name: "work",
    path: "/works/:id",
    title: "Title",
    view: lazy(() => import("../views/series.js"), "renderSeries"),
  },
  {
    name: "reader",
    path: "/reader/:id",
    title: "Reader",
    view: lazy(() => import("../views/reader.js"), "renderReader"),
  },
  {
    name: "collections",
    path: "/collections",
    title: "Collections",
    view: lazy(() => import("../views/collections.js"), "renderCollections"),
  },
  {
    name: "collection",
    path: "/collections/:id",
    title: "Collection",
    view: lazy(() => import("../views/collections.js"), "renderCollectionDetail"),
  },
  {
    name: "history",
    path: "/history",
    title: "History",
    view: lazy(() => import("../views/history.js"), "renderHistory"),
  },
  {
    name: "likes",
    path: "/likes",
    title: "Likes",
    view: lazy(() => import("../views/likes.js"), "renderLikes"),
  },
  {
    name: "translations",
    path: "/translations",
    title: "Translations",
    view: lazy(() => import("../views/translations.js"), "renderTranslations"),
  },
  {
    name: "admin",
    path: "/admin",
    title: "Admin console",
    view: lazy(() => import("../views/admin.js"), "renderAdmin"),
  },
  {
    name: "settings",
    path: "/settings",
    title: "Settings",
    view: lazy(() => import("../views/settings.js"), "renderSettings"),
  },
  {
    name: "api-docs",
    path: "/api",
    title: "API reference",
    view: lazy(() => import("../views/api_docs.js"), "renderApiDocs"),
  },
  {
    name: "login",
    path: "/login",
    title: "Sign in",
    view: lazy(() => import("../views/auth.js"), "renderLogin"),
  },
  {
    name: "setup",
    path: "/setup",
    title: "Set up Luthesca",
    view: lazy(() => import("../views/auth.js"), "renderSetup"),
  },
  {
    name: "ao3",
    path: "/ao3",
    title: "AO3",
    view: lazy(() => import("../views/ao3.js"), "renderAo3"),
  },
  {
    name: "ao3-session",
    path: "/ao3/session",
    title: "AO3 Account",
    view: lazy(() => import("../views/ao3_session.js"), "renderAo3Session"),
  },
  {
    name: "ao3-tag",
    path: "/ao3/tags/:tag",
    title: "AO3 Tag",
    view: lazy(() => import("../views/ao3_tag.js"), "renderAo3Tag"),
  },
  {
    name: "ao3-work",
    path: "/ao3/works/:id",
    title: "AO3 Work",
    view: lazy(() => import("../views/ao3_work.js"), "renderAo3Work"),
  },
  {
    name: "ao3-reader-chapter",
    path: "/ao3/read/:id/:chapter",
    title: "AO3 Reader",
    view: lazy(() => import("../views/ao3_reader.js"), "renderAo3Reader"),
  },
  {
    name: "ao3-reader",
    path: "/ao3/read/:id",
    title: "AO3 Reader",
    view: lazy(() => import("../views/ao3_reader.js"), "renderAo3Reader"),
  },
  {
    name: "not-found",
    path: "*",
    title: "Not found",
    view: lazy(() => import("../views/notfound.js"), "renderNotFound"),
  },
];

export default ROUTES;
