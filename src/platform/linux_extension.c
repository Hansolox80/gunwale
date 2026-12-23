/*
 * Loaded by WebKitGTK into its web processes, the only place where the headers
 * of every request can be changed and the selected text of a page is known at
 * once (WebView2 does both in the browser process, see `windows.rs`). Compiled
 * by `build.rs` and embedded in the browser.
 */
#include <webkit2/webkit-web-extension.h>

/* Same values as in `linux.rs`. */
enum { SEND_GPC = 1, SEND_DNT = 2, STRICT_REFERRER = 4 };

static guint32 policy;

/* What `privacy::referrer_for_navigation` does: other sites only learn the origin. */
static void trim_referrer(SoupMessageHeaders *headers, const char *uri) {
    const char *referrer = soup_message_headers_get_one(headers, "Referer");
    if (!referrer)
        return;
    g_autoptr(GUri) from = g_uri_parse(referrer, SOUP_HTTP_URI_FLAGS, NULL);
    g_autoptr(GUri) to = g_uri_parse(uri, SOUP_HTTP_URI_FLAGS, NULL);
    if (!from || !to || !g_uri_get_host(from) || !g_uri_get_host(to))
        return;
    gboolean same_scheme = g_str_equal(g_uri_get_scheme(from), g_uri_get_scheme(to));
    if (same_scheme && g_uri_get_port(from) == g_uri_get_port(to)
        && g_ascii_strcasecmp(g_uri_get_host(from), g_uri_get_host(to)) == 0)
        return;
    if (!same_scheme && g_str_equal(g_uri_get_scheme(from), "https")) {
        soup_message_headers_remove(headers, "Referer");
        return;
    }
    g_autofree char *origin =
        g_uri_join(SOUP_HTTP_URI_FLAGS, g_uri_get_scheme(from), NULL, g_uri_get_host(from), g_uri_get_port(from), "/", NULL, NULL);
    soup_message_headers_replace(headers, "Referer", origin);
}

static gboolean on_send_request(WebKitWebPage *page, WebKitURIRequest *request, WebKitURIResponse *redirect, gpointer data) {
    /* NULL for the browser's own pages. */
    SoupMessageHeaders *headers = webkit_uri_request_get_http_headers(request);
    if (!headers)
        return FALSE;
    if (policy & SEND_GPC)
        soup_message_headers_replace(headers, "Sec-GPC", "1");
    if (policy & SEND_DNT)
        soup_message_headers_replace(headers, "DNT", "1");
    if (policy & STRICT_REFERRER)
        trim_referrer(headers, webkit_uri_request_get_uri(request));
    return FALSE;
}

/* The text selected in the frame, or in the field, of a node. */
static const char SELECTED_TEXT[] =
    "(function (node) {"
    "  var doc = node.ownerDocument || node, field = doc.activeElement;"
    "  while (field && field.shadowRoot && field.shadowRoot.activeElement) field = field.shadowRoot.activeElement;"
    "  if (field && typeof field.selectionStart === 'number'"
    "      && (field.contains(node) || node.getRootNode().host === field))"
    "    return field.type === 'password' ? '' : field.value.substring(field.selectionStart, field.selectionEnd);"
    "  return String(doc.defaultView.getSelection());"
    "})";

/* The browser draws its own menu: tell it what is selected. */
static gboolean on_context_menu(WebKitWebPage *page, WebKitContextMenu *menu, WebKitWebHitTestResult *hit, gpointer data) {
    /* Out of reach of the page's own scripts. */
    static WebKitScriptWorld *world;
    if (!world)
        world = webkit_script_world_new();
    g_autoptr(JSCValue) node = webkit_web_hit_test_result_get_js_node(hit, world);
    if (!node)
        return FALSE;
    g_autoptr(JSCValue) selected_text = jsc_context_evaluate(jsc_value_get_context(node), SELECTED_TEXT, -1);
    g_autoptr(JSCValue) text = jsc_value_function_call(selected_text, JSC_TYPE_VALUE, node, G_TYPE_NONE);
    if (text && jsc_value_is_string(text)) {
        g_autofree char *selected = jsc_value_to_string(text);
        if (selected && g_utf8_validate(selected, -1, NULL))
            webkit_context_menu_set_user_data(menu, g_variant_new_string(selected));
    }
    return FALSE;
}

static void on_page_created(WebKitWebExtension *extension, WebKitWebPage *page, gpointer data) {
    g_signal_connect(page, "context-menu", G_CALLBACK(on_context_menu), NULL);
    g_signal_connect(page, "send-request", G_CALLBACK(on_send_request), NULL);
}

/* The settings changed while this process runs. */
static void on_message(WebKitWebExtension *extension, WebKitUserMessage *message, gpointer data) {
    GVariant *flags = webkit_user_message_get_parameters(message);
    if (flags && g_variant_is_of_type(flags, G_VARIANT_TYPE_UINT32))
        policy = g_variant_get_uint32(flags);
}

G_MODULE_EXPORT void webkit_web_extension_initialize_with_user_data(WebKitWebExtension *extension, GVariant *flags) {
    if (flags && g_variant_is_of_type(flags, G_VARIANT_TYPE_UINT32))
        policy = g_variant_get_uint32(flags);
    g_signal_connect(extension, "page-created", G_CALLBACK(on_page_created), NULL);
    g_signal_connect(extension, "user-message-received", G_CALLBACK(on_message), NULL);
}
