/*
 * Loaded by WebKitGTK into its web processes, the only place where the headers
 * of every request can be changed and the selected text of a page is known at
 * once (WebView2 does both in the browser process, see `windows.rs`). Compiled
 * by `build.rs` and embedded in the browser.
 */
#include <dlfcn.h>
#include <unistd.h>
#include <webkit2/webkit-web-extension.h>
#include <webkitdom/webkitdom.h>

/* Same values as in `linux.rs`. */
enum { SEND_GPC = 1, SEND_DNT = 2, STRICT_REFERRER = 4 };

static guint32 policy;
static WebKitWebExtension *this_extension;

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

/* Out of reach of the page's own scripts. */
static WebKitScriptWorld *own_world(void) {
    static WebKitScriptWorld *world;
    if (!world)
        world = webkit_script_world_new();
    return world;
}

/* The text selected in the frame, or in the field, of a node. One letter over `LONGEST_SELECTION` (app/mod.rs)
 * is enough for the browser to see that there is more, and never half of one. */
static const char SELECTED_TEXT[] =
    "(function (node) {"
    "  function some(text) { return text.slice(0, 65538).replace(/[\\uD800-\\uDBFF]$/, ''); }"
    "  var doc = node.ownerDocument || node, field = doc.activeElement;"
    "  while (field && field.shadowRoot && field.shadowRoot.activeElement) field = field.shadowRoot.activeElement;"
    "  if (field && typeof field.selectionStart === 'number'"
    "      && (field.contains(node) || node.getRootNode().host === field))"
    "    return field.type === 'password' ? '' : some(field.value.substring(field.selectionStart, field.selectionEnd));"
    "  return some(String(doc.defaultView.getSelection()));"
    "})";

/* The browser draws its own menu: tell it what is selected. */
static gboolean on_context_menu(WebKitWebPage *page, WebKitContextMenu *menu, WebKitWebHitTestResult *hit, gpointer data) {
    g_autoptr(JSCValue) node = webkit_web_hit_test_result_get_js_node(hit, own_world());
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

/* WebKit doesn't say in its request for files that the page wants a folder: tell the browser before
 * every click, whose own handlers run later. The listener is of WebKit's DOM and not a script, so
 * the page can't see or change it, and a frame costs no script world (200 KB). It misses inputs
 * outside the document or in a shadow tree: their clicks don't get here, or without the input. */
G_GNUC_BEGIN_IGNORE_DEPRECATIONS
static void on_click(WebKitDOMEventTarget *window, WebKitDOMEvent *event, WebKitWebPage *page) {
    g_autoptr(GObject) target = G_OBJECT(webkit_dom_event_get_target(event));
    gboolean folder = WEBKIT_DOM_IS_HTML_INPUT_ELEMENT(target)
        && webkit_dom_element_matches(WEBKIT_DOM_ELEMENT(target), "[type=file i][webkitdirectory]", NULL);
    webkit_web_page_send_message_to_view(
        page, webkit_user_message_new("folder-input", g_variant_new_boolean(folder)), NULL, NULL, NULL);
}

/* WebKitGTK before 2.54.1 gives the page no picture when one is pasted, only an empty event (bug 325114).
 * The first empty one stops here and the browser is asked for the picture. It goes to the field that was
 * pasted in as an event of its own, if that field still has the keyboard by then: gone and back is fine,
 * anything else cancels. A page that does nothing with it gets the engine's own paste, as before. */
static const char ON_PASTE[] =
    "(function (askForPicture) {"
    "  document.addEventListener('paste', function (event) {"
    "    var data = event.clipboardData;"
    "    if (!event.isTrusted || data.files.length || data.types.length || data.getData('text/plain')) return;"
    "    event.stopImmediatePropagation();"
    "    if (window.asked) { window.asked = false; return; }"
    "    event.preventDefault();"
    "    var target = event.composedPath()[0], root = target.getRootNode(), field = root.activeElement;"
    "    askForPicture(function (picture) {"
    "      if (!target.isConnected || root.activeElement !== field) return false;"
    "      if (picture) {"
    "        var files = new DataTransfer();"
    "        files.items.add(new File([picture], 'image.png', { type: 'image/png' }));"
    "        var paste = { bubbles: true, cancelable: true, composed: true, clipboardData: files };"
    "        if (!target.dispatchEvent(new ClipboardEvent('paste', paste))) return false;"
    "      }"
    "      return window.asked = true;"
    "    });"
    "  }, { capture: true, once: true });"
    "})";

static void on_picture(GObject *page, GAsyncResult *result, gpointer data) {
    g_autoptr(JSCValue) give = JSC_VALUE(data);
    g_autoptr(WebKitUserMessage) answer = webkit_web_page_send_message_to_view_finish(WEBKIT_WEB_PAGE(page), result, NULL);
    GVariant *png = answer ? webkit_user_message_get_parameters(answer) : NULL;
    JSCContext *context = jsc_value_get_context(give);
    g_autoptr(JSCValue) picture = NULL;
    gsize size = 0;
    const void *bytes = png ? g_variant_get_fixed_array(png, &size, 1) : NULL;
    if (size > 0) {
        picture = jsc_value_new_typed_array(context, JSC_TYPED_ARRAY_UINT8, size);
        memcpy(jsc_value_typed_array_get_data(picture, NULL), bytes, size);
    } else {
        picture = jsc_value_new_null(context);
    }
    g_autoptr(JSCValue) engines_turn = jsc_value_function_call(give, JSC_TYPE_VALUE, picture, G_TYPE_NONE);
    if (engines_turn && jsc_value_to_boolean(engines_turn))
        webkit_web_page_send_message_to_view(WEBKIT_WEB_PAGE(page), webkit_user_message_new("paste", NULL), NULL, NULL, NULL);
}

static void ask_for_picture(JSCValue *give, gpointer data) {
    WebKitWebPage *page = webkit_web_extension_get_page(this_extension, GPOINTER_TO_SIZE(data));
    if (page)
        webkit_web_page_send_message_to_view(
            page, webkit_user_message_new("clipboard-picture", NULL), NULL, on_picture, g_object_ref(give));
}

/* Only now does the frame get a script world: the page may be one that nobody pastes in. */
static void on_paste(WebKitDOMEventTarget *window, WebKitDOMEvent *event, WebKitFrame *frame) {
    g_autoptr(JSCContext) context = webkit_frame_get_js_context_for_script_world(frame, own_world());
    g_autoptr(JSCValue) listen = jsc_context_evaluate(context, ON_PASTE, -1);
    g_autoptr(JSCValue) ask = jsc_value_new_function(context, NULL, G_CALLBACK(ask_for_picture),
        g_object_get_data(G_OBJECT(frame), "page"), NULL, G_TYPE_NONE, 1, JSC_TYPE_VALUE);
    g_autoptr(JSCValue) nothing = jsc_value_function_call(listen, JSC_TYPE_VALUE, ask, G_TYPE_NONE);
}

static void listen(WebKitDOMDOMWindow *window, const char *kind, GClosure *closure) {
    g_closure_ref(closure);
    g_closure_sink(closure);
    webkit_dom_event_target_add_event_listener_with_closure(WEBKIT_DOM_EVENT_TARGET(window), kind, closure, TRUE);
    g_closure_unref(closure);
}

/* A new document in a frame, before its scripts run. */
static void on_window(WebKitScriptWorld *world, WebKitWebPage *page, WebKitFrame *frame, gpointer data) {
    g_autoptr(JSCContext) context = webkit_frame_get_js_context(frame);
    g_autoptr(JSCValue) value = jsc_context_get_value(context, "document");
    WebKitDOMNode *document = webkit_dom_node_for_js_value(value);
    if (!WEBKIT_DOM_IS_DOCUMENT(document))
        return;
    WebKitDOMDOMWindow *window = webkit_dom_document_get_default_view(WEBKIT_DOM_DOCUMENT(document));
    if (!window)
        return;
    /* Another page can keep the window of a closed one and click in it: the closures end with the page. */
    listen(window, "click", g_cclosure_new_object(G_CALLBACK(on_click), G_OBJECT(page)));
    g_object_set_data(G_OBJECT(frame), "page", GSIZE_TO_POINTER(webkit_web_page_get_id(page)));
    listen(window, "paste", g_cclosure_new_object(G_CALLBACK(on_paste), G_OBJECT(frame)));
    /* The listener lives as long as this reference, and WebKit lets go of the document in time. */
    g_object_set_data_full(G_OBJECT(document), "window", window, g_object_unref);
}
G_GNUC_END_IGNORE_DEPRECATIONS

/*
 * Nobody sees this page any more. The engine then keeps all that it needed to show it, and lets go of it
 * only when the whole computer runs short. What it does in that case is asked for here: old objects of the
 * scripts, code that it can compile again, decoded pictures. The page itself stays as it is.
 * These two are not in the public interface: an engine that doesn't have them goes on as before.
 */
static void give_memory_back(void) {
    void *(*handler)(void) = dlsym(RTLD_DEFAULT, "_ZN3WTF21MemoryPressureHandler9singletonEv");
    void (*begin)(void *) = dlsym(RTLD_DEFAULT, "_ZN3WTF21MemoryPressureHandler28beginSimulatedMemoryPressureEv");
    void (*end)(void *) = dlsym(RTLD_DEFAULT, "_ZN3WTF21MemoryPressureHandler26endSimulatedMemoryPressureEv");
    if (handler && begin && end) {
        begin(handler());
        end(handler());
    }
}

/* The card of a tab shows what its process takes, and nobody else knows which process that is. */
static gboolean on_question(WebKitWebPage *page, WebKitUserMessage *message, gpointer data) {
    const char *name = webkit_user_message_get_name(message);
    if (g_strcmp0(name, "give-back") == 0) {
        give_memory_back();
        return TRUE;
    }
    if (g_strcmp0(name, "process") != 0)
        return FALSE;
    webkit_user_message_send_reply(message, webkit_user_message_new("process", g_variant_new_int32(getpid())));
    return TRUE;
}

static void on_page_created(WebKitWebExtension *extension, WebKitWebPage *page, gpointer data) {
    g_signal_connect(page, "context-menu", G_CALLBACK(on_context_menu), NULL);
    g_signal_connect(page, "send-request", G_CALLBACK(on_send_request), NULL);
    g_signal_connect(page, "user-message-received", G_CALLBACK(on_question), NULL);
}

/* The settings changed while this process runs. */
static void on_message(WebKitWebExtension *extension, WebKitUserMessage *message, gpointer data) {
    GVariant *flags = webkit_user_message_get_parameters(message);
    if (flags && g_variant_is_of_type(flags, G_VARIANT_TYPE_UINT32))
        policy = g_variant_get_uint32(flags);
}

G_MODULE_EXPORT void webkit_web_extension_initialize_with_user_data(WebKitWebExtension *extension, GVariant *flags) {
    this_extension = extension;
    if (flags && g_variant_is_of_type(flags, G_VARIANT_TYPE_UINT32))
        policy = g_variant_get_uint32(flags);
    g_signal_connect(extension, "page-created", G_CALLBACK(on_page_created), NULL);
    g_signal_connect(webkit_script_world_get_default(), "window-object-cleared", G_CALLBACK(on_window), NULL);
    g_signal_connect(extension, "user-message-received", G_CALLBACK(on_message), NULL);
}
