/**
 * Luthesca — history-based client router (T4.3).
 *
 * Small SPA router on the History API (§A.1.7 "Orchestration": History API SPA
 * router). It only resolves routes and runs guards; view mounting/lifecycle is
 * owned by `app.js`.
 *
 * Features:
 *   - `:param` patterns with typed params + query parsing;
 *   - async guards (`/setup` bootstrap, auth gate, admin RBAC) returning a
 *     redirect path or null;
 *   - 404 fallback route;
 *   - same-origin `<a>` interception (no inline handlers);
 *   - latest-navigation-wins sequence so slow views never paint over newer ones;
 *   - document title + scroll restoration + `routechange` event for the shell.
 *
 * No bundler, no framework, no inline scripts.
 */

const REDIRECT_LOOP_LIMIT = 6;

function compilePattern(pattern) {
  const raw = String(pattern);
  if (raw === "*" || raw === "/*") {
    return { regex: /^\/.*$/, keys: [] };
  }
  const segments = raw.split("/").filter(Boolean);
  const keys = [];
  const regexParts = segments.map((segment) => {
    if (segment.startsWith(":")) {
      keys.push(segment.slice(1));
      return "([^/]+)";
    }
    return segment.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  });
  const source = `^/${regexParts.join("/")}${segments.length === 0 ? "" : "/?"}$`;
  return { regex: new RegExp(source), keys };
}

function safeDecode(value) {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function parseQuery(search) {
  const query = Object.create(null);
  const params = new URLSearchParams(search);
  for (const [key, value] of params) {
    if (Object.prototype.hasOwnProperty.call(query, key)) {
      const current = query[key];
      query[key] = Array.isArray(current) ? [...current, value] : [current, value];
    } else {
      query[key] = value;
    }
  }
  return query;
}

export function normalizePath(path) {
  let value = String(path ?? "/").trim();
  if (value === "") value = "/";
  if (!value.startsWith("/")) value = `/${value}`;
  // Collapse duplicate slashes, strip trailing slash (except root).
  value = value.replace(/\/{2,}/g, "/");
  if (value.length > 1 && value.endsWith("/")) value = value.slice(0, -1);
  return value;
}

export function splitLocation(href) {
  const url = new URL(href, location.origin);
  return { path: normalizePath(url.pathname), search: url.search, hash: url.hash, url };
}

/**
 * @typedef {{name: string, path: string, view: Function, title?: string|Function,
 *   layout?: string, nav?: string}} RouteDefinition
 */

export class Router {
  /**
   * @param {{routes: RouteDefinition[], guards?: Function[],
   *   onNavigate: Function, onNotFound?: Function, document?: Document}} options
   */
  constructor(options) {
    this.routes = [];
    this.guards = Array.isArray(options.guards) ? options.guards : [];
    this.onNavigate = options.onNavigate;
    this.onNotFound = options.onNotFound ?? null;
    this.doc = options.document ?? document;
    this.sequence = 0;
    this.current = null;
    this.started = false;
    this._onPopState = () => {
      this.dispatch({ path: this.doc.location.pathname, search: this.doc.location.search, replace: false, pop: true });
    };
    this._onClick = (event) => this.handleLinkClick(event);
    for (const route of options.routes ?? []) this.register(route);
  }

  register(route) {
    const compiled = compilePattern(route.path);
    this.routes.push({
      nav: route.name,
      title: route.title ?? null,
      layout: route.layout ?? null,
      load: route.view,
      ...compiled,
      path: route.path,
    });
    return this;
  }

  match(pathname) {
    const path = normalizePath(pathname);
    for (const route of this.routes) {
      const match = route.regex.exec(path);
      if (!match) continue;
      const params = {};
      route.keys.forEach((key, index) => {
        params[key] = safeDecode(match[index + 1]);
      });
      return { route, params, path };
    }
    return null;
  }

  /** Navigate programmatically. Resolves when the view finished mounting. */
  async navigate(path, options = {}) {
    const target = new URL(path, location.origin);
    const next = { path: normalizePath(target.pathname), search: target.search, hash: target.hash };
    return this.dispatch({ ...next, replace: options.replace === true, state: options.state ?? null, source: "push" });
  }

  /** Replace the current history entry (used for guard redirects). */
  replace(path, options = {}) {
    return this.navigate(path, { ...options, replace: true });
  }

  async dispatch(locationLike) {
    const path = normalizePath(locationLike.path);
    const search = locationLike.search ?? "";
    const started = this.started;
    const sequence = ++this.sequence;
    let redirects = 0;
    let finalLocation = { path, search, hash: locationLike.hash ?? "" };
    let context = this.makeContext(finalLocation);

    // Guard chain: each guard may return a redirect path. A guard that throws
    // fails CLOSED (W1-W2): its route is never mounted as if the guard had
    // allowed it — instead the navigation is redirected to the sign-in gate.
    for (let index = 0; index < this.guards.length; index += 1) {
      let redirect = null;
      try {
        redirect = await this.guards[index](context);
      } catch (error) {
        console.error("[router] guard failed", error);
        const next = `${context.path}${context.search ?? ""}`;
        redirect = context.path === "/login"
          ? "/"
          : `/login?next=${encodeURIComponent(next)}`;
      }
      if (redirect && typeof redirect === "string") {
        redirects += 1;
        if (redirects > REDIRECT_LOOP_LIMIT) {
          console.error("[router] redirect loop detected at", redirect);
          // Fail closed: never fall through to the route after a loop.
          return null;
        }
        const split = splitLocation(redirect);
        finalLocation = { path: split.path, search: split.search, hash: split.hash };
        context = this.makeContext(finalLocation);
        index = -1; // re-run the whole chain against the redirect target
      }
    }

    if (sequence !== this.sequence) return null; // a newer navigation won

    const match = this.match(finalLocation.path);
    context = this.makeContext(finalLocation, match);
    if (!match) {
      if (this.onNotFound) await this.onNotFound(context);
      return null;
    }
    if (started) {
      const redirected = finalLocation.path !== path
        || (finalLocation.search ?? "") !== search
        || (finalLocation.hash ?? "") !== (locationLike.hash ?? "");
      if (locationLike.pop && !redirected) {
        // already reflected in the address bar
      } else if (locationLike.replace || redirected) {
        this.doc.defaultView?.history.replaceState(locationLike.state ?? null, "", finalLocation.path + finalLocation.search + finalLocation.hash);
      } else {
        this.doc.defaultView?.history.pushState(locationLike.state ?? null, "", finalLocation.path + finalLocation.search + finalLocation.hash);
      }
    }
    this.current = context;
    this.lastSequence = sequence;
    const titleBeforeView = this.doc.title;
    try {
      await this.onNavigate(context);
    } catch (error) {
      console.error("[router] view navigation failed", error);
    }
    if (sequence === this.sequence) {
      this.emitRouteChange(context);
      // U6-24: detail routes set a dynamic document title from the loaded
      // work (`ctx.setTitle`); only fall back to the static route title when
      // the mounted view did not name the page itself.
      const title = typeof match.route.title === "function"
        ? match.route.title(context)
        : match.route.title;
      if (title && this.doc.title === titleBeforeView) this.doc.title = `${title} · Luthesca`;
    }
    return context;
  }

  makeContext(locationLike, match = null) {
    const path = locationLike.path;
    const search = locationLike.search ?? "";
    return {
      path,
      search,
      hash: locationLike.hash ?? "",
      query: parseQuery(search),
      params: match ? match.params : {},
      route: match ? match.route : null,
      name: match ? match.route.nav : null,
    };
  }

  emitRouteChange(context) {
    if (typeof window === "undefined") return;
    window.dispatchEvent(new CustomEvent("luthesca:routechange", { detail: context }));
  }

  /** Intercept plain left-clicks on same-origin links. */
  handleLinkClick(event) {
    if (event.defaultPrevented || event.button !== 0) return;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const anchor = event.target instanceof Element ? event.target.closest("a[href]") : null;
    if (!anchor) return;
    if (anchor.target && anchor.target !== "_self") return;
    if (anchor.hasAttribute("download") || anchor.dataset.external !== undefined) return;
    let url;
    try {
      url = new URL(anchor.getAttribute("href"), location.origin);
    } catch {
      return;
    }
    if (url.origin !== location.origin) return;
    if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/wasm/") || url.pathname.startsWith("/css/") || url.pathname.startsWith("/js/")) return;
    if (url.protocol !== "http:" && url.protocol !== "https:") return;
    // Plain left click on the same page only updates the hash natively.
    if (url.pathname === location.pathname && url.search === location.search && url.hash !== "") return;
    event.preventDefault();
    this.navigate(url.pathname + url.search + url.hash);
  }

  /** Boot: paint the current location without pushing a duplicate entry. */
  async start() {
    this.started = true;
    window.addEventListener("popstate", this._onPopState);
    document.addEventListener("click", this._onClick);
    return this.dispatch({
      path: location.pathname,
      search: location.search,
      hash: location.hash,
      replace: true,
      pop: true,
    });
  }

  stop() {
    window.removeEventListener("popstate", this._onPopState);
    document.removeEventListener("click", this._onClick);
    this.started = false;
  }

  /** Update the URL without mounting a view (e.g. search dialog `?q=`). */
  syncQuery(changes = {}, options = {}) {
    const url = new URL(location.href);
    for (const [key, value] of Object.entries(changes)) {
      if (value === undefined || value === null || value === "") url.searchParams.delete(key);
      else url.searchParams.set(key, String(value));
    }
    const next = `${url.pathname}${url.search}${url.hash}`;
    this.doc.defaultView?.history[options.replace === false ? "pushState" : "replaceState"](null, "", next);
    return next;
  }
}

export function createRouter(options) {
  return new Router(options);
}

export default createRouter;
