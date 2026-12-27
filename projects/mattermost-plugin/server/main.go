package main

import (
	"embed"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/mattermost/mattermost/server/public/model"
	"github.com/mattermost/mattermost/server/public/plugin"
)

const defaultBridgeURL = "http://host.docker.internal:8090"

// Renderer packages promoted into the repo are copied into server/renderers by
// build.ps1 and embedded here, so a rebuild/deploy ships them as built-ins.
//
//go:embed renderers
var builtinRenderers embed.FS

type configuration struct {
	BridgeURL        string
	IntegrationToken string
}

type Plugin struct {
	plugin.MattermostPlugin
	cfgLock sync.RWMutex
	cfg     configuration
	client  *http.Client
}

func main() {
	plugin.ClientMain(&Plugin{})
}

func (p *Plugin) OnActivate() error {
	p.client = &http.Client{Timeout: 60 * time.Second}
	return p.OnConfigurationChange()
}

func (p *Plugin) OnConfigurationChange() error {
	var cfg configuration
	if err := p.API.LoadPluginConfiguration(&cfg); err != nil {
		return err
	}
	cfg.BridgeURL = strings.TrimRight(strings.TrimSpace(cfg.BridgeURL), "/")
	if cfg.BridgeURL == "" {
		cfg.BridgeURL = defaultBridgeURL
	}
	cfg.IntegrationToken = strings.TrimSpace(cfg.IntegrationToken)
	p.cfgLock.Lock()
	p.cfg = cfg
	p.cfgLock.Unlock()
	return nil
}

func (p *Plugin) getConfig() configuration {
	p.cfgLock.RLock()
	defer p.cfgLock.RUnlock()
	return p.cfg
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func writeError(w http.ResponseWriter, status int, msg string) {
	writeJSON(w, status, map[string]any{"ok": false, "error": msg})
}

func (p *Plugin) bridgeRequest(method, path string, body io.Reader) (*http.Request, error) {
	cfg := p.getConfig()
	req, err := http.NewRequest(method, cfg.BridgeURL+path, body)
	if err != nil {
		return nil, err
	}
	if cfg.IntegrationToken != "" {
		req.Header.Set("X-SuperAgent-Token", cfg.IntegrationToken)
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	return req, nil
}

func (p *Plugin) proxyJSON(w http.ResponseWriter, method, path string, body io.Reader) {
	req, err := p.bridgeRequest(method, path, body)
	if err != nil {
		writeError(w, http.StatusInternalServerError, err.Error())
		return
	}
	resp, err := p.client.Do(req)
	if err != nil {
		writeError(w, http.StatusBadGateway, "无法连接 Super Agent Bridge："+err.Error())
		return
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 8<<20))
	if err != nil {
		writeError(w, http.StatusBadGateway, "读取 Bridge 响应失败："+err.Error())
		return
	}
	if ct := resp.Header.Get("Content-Type"); ct != "" {
		w.Header().Set("Content-Type", ct)
	} else {
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
	}
	w.WriteHeader(resp.StatusCode)
	_, _ = w.Write(raw)
}

func (p *Plugin) proxyBinary(w http.ResponseWriter, bridgePath string) {
	req, err := p.bridgeRequest(http.MethodGet, bridgePath, nil)
	if err != nil {
		writeError(w, http.StatusInternalServerError, err.Error())
		return
	}
	resp, err := p.client.Do(req)
	if err != nil {
		writeError(w, http.StatusBadGateway, "无法连接 Super Agent Bridge："+err.Error())
		return
	}
	defer resp.Body.Close()
	for _, key := range []string{"Content-Type", "Content-Disposition", "Content-Length"} {
		if v := resp.Header.Get(key); v != "" {
			w.Header().Set(key, v)
		}
	}
	if w.Header().Get("Content-Type") == "" {
		w.Header().Set("Content-Type", "application/octet-stream")
	}
	w.WriteHeader(resp.StatusCode)
	_, _ = io.Copy(w, resp.Body)
}

func (p *Plugin) proxyDownload(w http.ResponseWriter, artifactID string) {
	p.proxyBinary(w, "/api/integration/artifacts/"+url.PathEscape(artifactID)+"/download")
}

func contentTypeFor(rel string) string {
	lower := strings.ToLower(rel)
	switch {
	case strings.HasSuffix(lower, ".html"), strings.HasSuffix(lower, ".htm"):
		return "text/html; charset=utf-8"
	case strings.HasSuffix(lower, ".js"), strings.HasSuffix(lower, ".mjs"):
		return "application/javascript; charset=utf-8"
	case strings.HasSuffix(lower, ".css"):
		return "text/css; charset=utf-8"
	case strings.HasSuffix(lower, ".json"):
		return "application/json; charset=utf-8"
	case strings.HasSuffix(lower, ".svg"):
		return "image/svg+xml"
	case strings.HasSuffix(lower, ".png"):
		return "image/png"
	default:
		return "application/octet-stream"
	}
}

func (p *Plugin) rendererFile(typeID, version, rel string) ([]byte, int, error) {
	if strings.Contains(rel, "..") || strings.Contains(rel, "\\") {
		return nil, http.StatusBadRequest, fmt.Errorf("invalid renderer path")
	}
	if data, err := builtinRenderers.ReadFile("renderers/" + typeID + "/" + version + "/" + rel); err == nil {
		return data, http.StatusOK, nil
	}
	req, err := p.bridgeRequest(http.MethodGet, "/api/integration/renderers/"+url.PathEscape(typeID)+"/"+url.PathEscape(version)+"/"+rel, nil)
	if err != nil {
		return nil, http.StatusInternalServerError, err
	}
	resp, err := p.client.Do(req)
	if err != nil {
		return nil, http.StatusBadGateway, err
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 4<<20))
	if err != nil {
		return nil, http.StatusBadGateway, err
	}
	return raw, resp.StatusCode, nil
}

var (
	reRendererCSS = regexp.MustCompile(`(?i)<link[^>]*styles\.css[^>]*>`)
	reRendererJS  = regexp.MustCompile(`(?i)<script[^>]*renderer\.js[^>]*>\s*</script>`)
)

func escapeClosingTag(s, tag string) string {
	return regexp.MustCompile(`(?i)</`+tag).ReplaceAllString(s, "<\\/"+tag)
}

// serveRendererBundle returns a single self-contained HTML document with inline
// CSS/JS. Loading it as the iframe src (not srcdoc) avoids inheriting the
// parent's CSP (script-src 'self') and avoids ORB on opaque-origin subresources.
func (p *Plugin) serveRendererBundle(w http.ResponseWriter, rest string) {
	parts := strings.SplitN(rest, "/", 3)
	if len(parts) != 3 || parts[2] != "bundle.html" {
		writeError(w, http.StatusNotFound, "renderer bundle not found")
		return
	}
	typeID, version := parts[0], parts[1]
	index, st, err := p.rendererFile(typeID, version, "renderer/index.html")
	if err != nil || st != http.StatusOK {
		writeError(w, st, "renderer index missing")
		return
	}
	css, st, err := p.rendererFile(typeID, version, "renderer/styles.css")
	if err != nil || st != http.StatusOK {
		css = []byte("")
	}
	js, st, err := p.rendererFile(typeID, version, "renderer/renderer.js")
	if err != nil || st != http.StatusOK {
		writeError(w, http.StatusNotFound, "renderer script missing")
		return
	}
	html := string(index)
	styleTag := "<style>" + escapeClosingTag(string(css), "style") + "</style>"
	scriptTag := "<script>" + escapeClosingTag(string(js), "script") + "</script>"
	if reRendererCSS.MatchString(html) {
		html = reRendererCSS.ReplaceAllString(html, styleTag)
	} else {
		html = strings.Replace(html, "</head>", styleTag+"</head>", 1)
	}
	if reRendererJS.MatchString(html) {
		html = reRendererJS.ReplaceAllString(html, scriptTag)
	} else {
		html = strings.Replace(html, "</body>", scriptTag+"</body>", 1)
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Cache-Control", "no-cache")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write([]byte(html))
}

func (p *Plugin) serveRenderer(w http.ResponseWriter, rest string) {
	if strings.Contains(rest, "..") || strings.Contains(rest, "\\") {
		writeError(w, http.StatusBadRequest, "invalid renderer path")
		return
	}
	// The iframe uses sandbox="allow-scripts" (opaque origin), so its subresource
	// requests are cross-origin. Mark renderer assets explicitly CORS-readable /
	// cross-origin loadable, otherwise Chromium blocks renderer.js/styles.css
	// with ERR_BLOCKED_BY_ORB.
	w.Header().Set("Cross-Origin-Resource-Policy", "cross-origin")
	w.Header().Set("Access-Control-Allow-Origin", "*")
	w.Header().Set("Cache-Control", "no-cache")
	// Built-in (promoted) renderer first, then the Bridge's experimental registry.
	if data, err := builtinRenderers.ReadFile("renderers/" + rest); err == nil {
		w.Header().Set("Content-Type", contentTypeFor(rest))
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(data)
		return
	}
	p.proxyBinary(w, "/api/integration/renderers/"+rest)
}

// safeResponseWriter guards against Mattermost's RPC ResponseWriter returning a
// nil http.Header when the client disconnects / RPC stream breaks mid-request
// (Header() then returns nil and Header().Set panics the whole plugin process).
type safeResponseWriter struct {
	http.ResponseWriter
	header http.Header
}

func newSafeResponseWriter(w http.ResponseWriter) *safeResponseWriter {
	return &safeResponseWriter{ResponseWriter: w, header: make(http.Header)}
}

func (w *safeResponseWriter) Header() http.Header { return w.header }

func (w *safeResponseWriter) syncHeader() {
	if dst := w.ResponseWriter.Header(); dst != nil {
		for k, v := range w.header {
			dst[k] = v
		}
	}
}

func (w *safeResponseWriter) WriteHeader(code int) {
	w.syncHeader()
	w.ResponseWriter.WriteHeader(code)
}

func (w *safeResponseWriter) Write(b []byte) (int, error) {
	w.syncHeader()
	return w.ResponseWriter.Write(b)
}

func (p *Plugin) ServeHTTP(_ *plugin.Context, rawWriter http.ResponseWriter, r *http.Request) {
	w := newSafeResponseWriter(rawWriter)
	userID := r.Header.Get("Mattermost-User-ID")
	if userID == "" {
		writeError(w, http.StatusUnauthorized, "未登录")
		return
	}
	path := r.URL.Path
	switch {
	case path == "/api/v1/health" && r.Method == http.MethodGet:
		writeJSON(w, http.StatusOK, map[string]any{"ok": true, "bridge": p.getConfig().BridgeURL})
	case path == "/api/v1/roots" && r.Method == http.MethodGet:
		p.proxyJSON(w, http.MethodGet, "/api/integration/roots", nil)
	case strings.HasPrefix(path, "/api/v1/roots/") && r.Method == http.MethodGet:
		id := strings.TrimPrefix(path, "/api/v1/roots/")
		if id == "" || strings.Contains(id, "/") {
			writeError(w, http.StatusNotFound, "root not found")
			return
		}
		p.proxyJSON(w, http.MethodGet, "/api/integration/roots/"+url.PathEscape(id), nil)
	case path == "/api/v1/deliverables" && r.Method == http.MethodGet:
		bridgePath := "/api/integration/deliverables"
		if r.URL.RawQuery != "" {
			bridgePath += "?" + r.URL.RawQuery
		}
		p.proxyJSON(w, http.MethodGet, bridgePath, nil)
	case strings.HasPrefix(path, "/api/v1/deliverables/") && r.Method == http.MethodGet:
		rest := strings.TrimPrefix(path, "/api/v1/deliverables/")
		if strings.HasSuffix(rest, "/bundle.zip") {
			rootID := strings.TrimSuffix(rest, "/bundle.zip")
			if rootID == "" || strings.Contains(rootID, "/") {
				writeError(w, http.StatusBadRequest, "invalid root id")
				return
			}
			p.proxyBinary(w, "/api/integration/deliverables/"+url.PathEscape(rootID)+"/bundle.zip")
			return
		}
		if rest == "" || strings.Contains(rest, "/") {
			writeError(w, http.StatusNotFound, "deliverable not found")
			return
		}
		p.proxyJSON(w, http.MethodGet, "/api/integration/deliverables/"+url.PathEscape(rest), nil)
	case strings.HasPrefix(path, "/api/v1/renderers/") && r.Method == http.MethodGet:
		rest := strings.TrimPrefix(path, "/api/v1/renderers/")
		if strings.HasSuffix(rest, "/bundle.html") {
			p.serveRendererBundle(w, rest)
		} else {
			p.serveRenderer(w, rest)
		}
	case strings.HasPrefix(path, "/api/v1/artifacts/") && strings.HasSuffix(path, "/file") && r.Method == http.MethodGet:
		id := strings.TrimPrefix(path, "/api/v1/artifacts/")
		id = strings.TrimSuffix(id, "/file")
		if id == "" || strings.Contains(id, "/") {
			writeError(w, http.StatusBadRequest, "invalid artifact id")
			return
		}
		p.proxyBinary(w, "/api/integration/artifacts/"+url.PathEscape(id)+"/download")
	case path == "/api/v1/actions" && r.Method == http.MethodPost:
		raw, err := io.ReadAll(io.LimitReader(r.Body, 1<<20))
		if err != nil {
			writeError(w, http.StatusBadRequest, "读取请求失败")
			return
		}
		var body map[string]any
		if err := json.Unmarshal(raw, &body); err != nil || body == nil {
			writeError(w, http.StatusBadRequest, "invalid json")
			return
		}
		body["user_id"] = "mm:" + userID
		if user, appErr := p.API.GetUser(userID); appErr == nil && user != nil && user.Username != "" {
			body["user_name"] = user.Username
		} else {
			body["user_name"] = "Mattermost 用户"
		}
		payload, _ := json.Marshal(body)
		p.proxyJSON(w, http.MethodPost, "/api/integration/actions", strings.NewReader(string(payload)))
	case strings.HasPrefix(path, "/api/v1/artifacts/") && strings.HasSuffix(path, "/download") && r.Method == http.MethodGet:
		id := strings.TrimPrefix(path, "/api/v1/artifacts/")
		id = strings.TrimSuffix(id, "/download")
		if id == "" || strings.Contains(id, "/") {
			writeError(w, http.StatusBadRequest, "invalid artifact id")
			return
		}
		p.proxyDownload(w, id)
	default:
		writeError(w, http.StatusNotFound, fmt.Sprintf("unknown endpoint %s %s", r.Method, path))
	}
}

// keep model referenced for documentation/typing parity with Mattermost SDK.
var _ = model.User{}
