/**
 * Luthesca — AO3 client for the `/api/v1/ao3/*` contract.
 *
 * Extracted from `api.js` to respect the 800-LOC modularity ceiling; the
 * parent module re-exports `ao3` (and exposes it as `api.ao3`) so every
 * existing `import { api } from "../api.js"` call site keeps working.
 */

import { del, enc, patch, post, requestData } from "./api.js";

export const ao3 = {
  session: {
    get: (opts = {}) => requestData("/ao3/session", opts),
    importCookies: (payload, opts = {}) => post("/ao3/session/cookies", payload, opts),
    handoff: (payload, opts = {}) => post("/ao3/session/handoff", payload, opts),
    login: (payload, opts = {}) => post("/ao3/session/login", payload, opts),
    logout: (opts = {}) => post("/ao3/session/logout", {}, opts),
    ping: (opts = {}) => post("/ao3/session/ping", {}, opts),
    refreshToken: (opts = {}) => post("/ao3/session/token", {}, opts),
  },
  cached: (query = {}, opts = {}) => requestData("/ao3/cached", { ...opts, query }),
  continueReading: (query = {}, opts = {}) => requestData("/ao3/continue", { ...opts, query }),
  search: (query = {}, opts = {}) => requestData("/ao3/search", { ...opts, query }),
  tagWorks: (tag, query = {}, opts = {}) => requestData(`/ao3/tags/${enc(tag)}/works`, { ...opts, query }),
  tags: (query = {}, opts = {}) => requestData("/ao3/tags", { ...opts, query }),
  knownTags: (query = {}, opts = {}) => requestData("/ao3/known-tags", { ...opts, query }),
  fandoms: (medium, opts = {}) => requestData("/ao3/fandoms", { ...opts, query: typeof medium === "string" ? { medium } : medium }),
  autocomplete: (kind, term, opts = {}) => {
    const { live, ...rest } = opts;
    return requestData("/ao3/autocomplete", {
      ...rest,
      query: live ? { kind, term, live: 1 } : { kind, term },
    });
  },
  list: (kind, query = {}, opts = {}) => requestData(`/ao3/lists/${enc(kind)}`, { ...opts, query }),
  work: (workId, opts = {}) => requestData(`/ao3/works/${enc(workId)}`, opts),
  chapter: (workId, idx, opts = {}) => requestData(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}`, opts),
  fetchImage: (workId, url, opts = {}) => post("/ao3/images/fetch", { work_id: workId, url }, opts),
  saveProgress: (workId, payload, opts = {}) => requestData(`/ao3/works/${enc(workId)}/progress`, { ...opts, method: "PUT", body: payload, keepalive: true }),
  comments: (workId, query = {}, opts = {}) => requestData(`/ao3/works/${enc(workId)}/comments`, { ...opts, query }),
  postComment: (workId, payload, opts = {}) => post(`/ao3/works/${enc(workId)}/comments`, payload, opts),
  updateComment: (commentId, payload, opts = {}) => patch(`/ao3/comments/${enc(commentId)}`, payload, opts),
  deleteComment: (commentId, opts = {}) => del(`/ao3/comments/${enc(commentId)}`, opts),
  kudos: (workId, opts = {}) => post(`/ao3/works/${enc(workId)}/kudos`, {}, opts),
  subscribe: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/subscribe`, payload, opts),
  unsubscribe: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/subscribe`, opts),
  markForLater: (workId, opts = {}) => post(`/ao3/works/${enc(workId)}/mark-for-later`, {}, opts),
  markAsRead: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/mark-for-later`, opts),
  bookmark: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/bookmark`, payload, opts),
  updateBookmark: (bookmarkId, payload, opts = {}) => patch(`/ao3/bookmarks/${enc(bookmarkId)}`, payload, opts),
  deleteBookmark: (bookmarkId, opts = {}) => del(`/ao3/bookmarks/${enc(bookmarkId)}`, opts),
  audit: (query = {}, opts = {}) => requestData("/ao3/audit", { ...opts, query }),
  translation: {
    getPrefs: (opts = {}) => requestData("/ao3/translation/prefs", opts),
    patchPrefs: (payload, opts = {}) => patch("/ao3/translation/prefs", payload, opts),
    jobs: (query = {}, opts = {}) => requestData("/ao3/translation/jobs", { ...opts, query }),
    cancelActive: (opts = {}) => del("/ao3/translation/jobs", opts),
    translateWork: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/translate`, payload, opts),
    cancelWork: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/translate`, opts),
    start: (workId, idx, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}/translate`, payload, opts),
    cancel: (workId, idx, opts = {}) => del(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}/translate`, opts),
  },
};

export default ao3;
