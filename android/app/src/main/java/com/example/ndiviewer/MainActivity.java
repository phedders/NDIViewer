package com.example.ndiviewer;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.StateListDrawable;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.ArrayAdapter;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;

import org.json.JSONObject;

import java.util.List;
import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Source discovery, cache and manual connection screen. */
public final class MainActivity extends Activity {
    private static final String PREFS = "ndi_viewer_settings";
    private static final String P_SHOW_LOCAL = "show_local";
    private static final String P_GROUPS = "groups";
    private static final String P_EXTRA_IPS = "extra_ips";
    private static final String P_COLOR_FORMAT = "color_format";
    private static final String P_BANDWIDTH = "bandwidth";

    private static final Pattern URL_ONLY =
            Pattern.compile("^[A-Za-z0-9._-]+:[0-9]{1,5}$");

    private SourceStore store;
    private SourceAdapter adapter;
    private ListView list;
    private TextView status;
    private TextView empty;
    private EditText filter;

    private volatile boolean discovering;
    private boolean resumed;
    private Thread discoveryThread;
    private String discoveryError;
    private WifiManager.MulticastLock multicastLock;

    private boolean showLocal = true;
    private String groups = "";
    private String extraIps = "";
    private int colorFormat = 0;
    private int bandwidth = 0;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        NdiTransport.configure(this);
        store = new SourceStore(this);
        loadSettings();
        buildUi();
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        acquireMulticastLock();
        startDiscovery();
    }

    @Override
    protected void onPause() {
        resumed = false;
        stopDiscovery();
        releaseMulticastLock();
        super.onPause();
    }

    private void buildUi() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(Ui.BG);
        applyInsets(root);

        LinearLayout header = new LinearLayout(this);
        header.setOrientation(LinearLayout.VERTICAL);
        header.setPadding(Ui.dp(this, 18), Ui.dp(this, 18), Ui.dp(this, 18), Ui.dp(this, 8));

        TextView title = Ui.text(this, "NDI Viewer", 27, Ui.TEXT, true);
        TextView subtitle = Ui.text(this,
                "Discover, cache and open NDI streams on your network", 12, Ui.MUTED, false);
        subtitle.setPadding(0, Ui.dp(this, 3), 0, 0);
        header.addView(title);
        header.addView(subtitle);
        root.addView(header);

        filter = new EditText(this);
        filter.setHint("Filter sources");
        filter.setSingleLine(true);
        filter.setInputType(InputType.TYPE_CLASS_TEXT);
        filter.setTextSize(14);
        filter.setTextColor(Ui.TEXT);
        filter.setHintTextColor(Ui.FAINT);
        filter.setBackground(Ui.rounded(Ui.PANEL, Ui.dp(this, 10)));
        filter.setPadding(Ui.dp(this, 14), Ui.dp(this, 9), Ui.dp(this, 14), Ui.dp(this, 9));
        if (isTelevision()) {
            // A TV remote should land on the source list, not the text filter.
            filter.setFocusable(false);
            filter.setFocusableInTouchMode(false);
        }
        LinearLayout.LayoutParams filterParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        filterParams.setMargins(Ui.dp(this, 18), Ui.dp(this, 4), Ui.dp(this, 18), Ui.dp(this, 10));
        root.addView(filter, filterParams);

        FrameLayout listWrap = new FrameLayout(this);
        LinearLayout.LayoutParams listWrapParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f);
        root.addView(listWrap, listWrapParams);

        list = new ListView(this);
        list.setDivider(null);
        list.setDividerHeight(0);
        list.setPadding(0, Ui.dp(this, 4), 0, Ui.dp(this, 4));
        list.setClipToPadding(false);
        list.setBackgroundColor(Ui.BG);
        StateListDrawable selector = new StateListDrawable();
        selector.addState(new int[]{android.R.attr.state_pressed},
                Ui.rounded(Ui.PANEL_LIGHT, Ui.dp(this, 10)));
        selector.addState(new int[]{}, new ColorDrawable(0x00000000));
        list.setSelector(selector);
        listWrap.addView(list, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        empty = Ui.text(this,
                "Searching for NDI sources…\n\nCached sources remain here for quick selection.",
                14, Ui.FAINT, false);
        empty.setGravity(Gravity.CENTER);
        empty.setPadding(Ui.dp(this, 30), Ui.dp(this, 30), Ui.dp(this, 30), Ui.dp(this, 30));
        listWrap.addView(empty, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        list.setEmptyView(empty);

        adapter = new SourceAdapter(this);
        list.setAdapter(adapter);

        status = Ui.text(this, "Starting NDI discovery…", 11, Ui.MUTED, false);
        status.setPadding(Ui.dp(this, 18), Ui.dp(this, 2), Ui.dp(this, 18), Ui.dp(this, 8));
        root.addView(status);

        LinearLayout buttons = new LinearLayout(this);
        buttons.setOrientation(LinearLayout.HORIZONTAL);
        buttons.setPadding(Ui.dp(this, 8), 0, Ui.dp(this, 8), Ui.dp(this, 10));
        root.addView(buttons);

        addButton(buttons, "Rescan", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                restartDiscovery();
            }
        });
        addButton(buttons, "Manual", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showManualDialog();
            }
        });
        addButton(buttons, "Settings", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showSettingsDialog();
            }
        });
        addButton(buttons, "About", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showAboutDialog();
            }
        });

        filter.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {
            }

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {
                adapter.setFilter(s.toString());
                updateEmptyText();
            }

            @Override
            public void afterTextChanged(Editable s) {
            }
        });

        list.setOnItemClickListener((parent, view, position, id) ->
                openSource(adapter.getItem(position), false));
        list.setOnItemLongClickListener((parent, view, position, id) -> {
            showSourceMenu(adapter.getItem(position));
            return true;
        });

        setContentView(root);
        list.requestFocus();
        refreshList();
    }

    private boolean isTelevision() {
        return getPackageManager().hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                || (getResources().getConfiguration().uiMode
                & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
    }

    private void addButton(LinearLayout parent, String label, View.OnClickListener listener) {
        TextView button = Ui.button(this, label);
        button.setOnClickListener(listener);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        params.setMargins(Ui.dp(this, 4), 0, Ui.dp(this, 4), 0);
        parent.addView(button, params);
    }

    private void applyInsets(View root) {
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            int top;
            int bottom;
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars());
                top = bars.top;
                bottom = bars.bottom;
            } else {
                top = insets.getSystemWindowInsetTop();
                bottom = insets.getSystemWindowInsetBottom();
            }
            view.setPadding(0, top, 0, bottom);
            return insets;
        });
    }

    private void acquireMulticastLock() {
        try {
            WifiManager wifi = (WifiManager) getApplicationContext()
                    .getSystemService(Context.WIFI_SERVICE);
            if (wifi != null && multicastLock == null) {
                multicastLock = wifi.createMulticastLock("ndi-viewer");
                multicastLock.setReferenceCounted(false);
                multicastLock.acquire();
            }
        } catch (Throwable ignored) {
            // NDI can still work over Ethernet / unicast without this lock.
        }
    }

    private void releaseMulticastLock() {
        if (multicastLock != null) {
            try {
                multicastLock.release();
            } catch (Throwable ignored) {
            }
            multicastLock = null;
        }
    }

    private void startDiscovery() {
        if (discovering || !resumed) {
            return;
        }
        discovering = true;
        discoveryError = null;
        status.setTextColor(Ui.MUTED);
        status.setText("Searching for NDI sources…");

        final boolean local = showLocal;
        final String groupText = groups;
        final String extraText = extraIps;

        discoveryThread = new Thread(() -> {
            try {
                NdiDiscovery.start(local, groupText, extraText);
                while (discovering) {
                    String[] pairs = NdiDiscovery.poll(400);
                    store.updateDiscovered(pairs);
                    if (isFinishing() || isDestroyed()) {
                        break;
                    }
                    runOnUiThread(MainActivity.this::refreshList);
                }
            } catch (Throwable error) {
                String message = error.getMessage();
                if (message == null || message.isEmpty()) {
                    message = error.getClass().getSimpleName();
                }
                discoveryError = message;
                if (!isFinishing() && !isDestroyed()) {
                    final String shown = message;
                    runOnUiThread(() -> {
                        status.setTextColor(Ui.RED);
                        status.setText("NDI unavailable: " + shown);
                    });
                }
            } finally {
                NdiDiscovery.stop();
                discovering = false;
            }
        }, "ndi-discovery");
        discoveryThread.start();
    }

    private void stopDiscovery() {
        discovering = false;
        Thread thread = discoveryThread;
        discoveryThread = null;
        if (thread != null && thread != Thread.currentThread()) {
            try {
                thread.join(1200);
            } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
            }
        }
    }

    private void restartDiscovery() {
        status.setTextColor(Ui.MUTED);
        status.setText("Refreshing discovery…");
        Thread thread = new Thread(() -> {
            stopDiscovery();
            if (!isFinishing() && !isDestroyed()) {
                runOnUiThread(MainActivity.this::startDiscovery);
            }
        }, "ndi-discovery-restart");
        thread.start();
    }

    private void refreshList() {
        List<SourceStore.Entry> entries = store.snapshot();
        adapter.setEntries(entries);
        adapter.setFilter(filter == null ? "" : filter.getText().toString());

        if (discoveryError != null) {
            status.setTextColor(Ui.RED);
            status.setText("NDI unavailable: " + discoveryError);
        } else {
            int live = 0;
            for (SourceStore.Entry entry : entries) {
                if (entry.live) {
                    live++;
                }
            }
            status.setTextColor(Ui.MUTED);
            status.setText(String.format(Locale.US,
                    "%d live • %d cached • tap to open", live, entries.size()));
        }
        updateEmptyText();
    }

    private void updateEmptyText() {
        String query = filter == null ? "" : filter.getText().toString().trim();
        if (!query.isEmpty()) {
            empty.setText("No sources match \"" + query + "\".");
        } else {
            empty.setText("Searching for NDI sources…\n\n"
                    + "Cached sources remain here for quick selection.");
        }
    }

    private void showSourceMenu(SourceStore.Entry entry) {
        AlertDialog.Builder builder = new AlertDialog.Builder(this);
        builder.setTitle(entry.name);
        builder.setItems(new String[]{"Open", "Remove from cache"}, (dialog, which) -> {
            if (which == 0) {
                openSource(entry, false);
            } else {
                store.remove(entry.name);
                refreshList();
            }
        });
        builder.show();
    }

    private void openSource(SourceStore.Entry entry, boolean forceManualUrl) {
        Intent intent = new Intent(this, ViewerActivity.class);
        intent.putExtra(ViewerActivity.EXTRA_DISPLAY_NAME, entry.name);
        intent.putExtra(ViewerActivity.EXTRA_CONNECT_NAME,
                entry.urlOnly || forceManualUrl ? "" : entry.name);
        intent.putExtra(ViewerActivity.EXTRA_CONNECT_URL, entry.url);
        startActivity(intent);
    }

    private void showManualDialog() {
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(Ui.dp(this, 20), Ui.dp(this, 8), Ui.dp(this, 20), 0);

        TextView note = Ui.text(this,
                "Enter an NDI source name, or a direct host:port endpoint. "
                        + "Manual entries are added to the cache.",
                12, Ui.MUTED, false);
        container.addView(note);

        EditText input = new EditText(this);
        input.setHint("Camera name or 192.168.1.10:5961");
        input.setSingleLine(true);
        input.setInputType(InputType.TYPE_CLASS_TEXT);
        input.setTextColor(Ui.TEXT);
        input.setHintTextColor(Ui.FAINT);
        container.addView(input);

        AlertDialog dialog = new AlertDialog.Builder(this)
                .setTitle("Manual source")
                .setView(container)
                .setPositiveButton("Connect", null)
                .setNeutralButton("Save", null)
                .setNegativeButton("Cancel", null)
                .create();
        dialog.setOnShowListener(ignored -> {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                SourceStore.Entry entry = parseManualInput(input.getText().toString(), true);
                if (entry != null) {
                    dialog.dismiss();
                }
            });
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
                SourceStore.Entry entry = parseManualInput(input.getText().toString(), false);
                if (entry != null) {
                    dialog.dismiss();
                    refreshList();
                }
            });
        });
        dialog.show();
    }

    private SourceStore.Entry parseManualInput(String raw, boolean open) {
        String value = raw == null ? "" : raw.trim();
        if (value.isEmpty()) {
            Ui.toast(this, "Enter a source name or host:port");
            return null;
        }
        if (value.startsWith("ndi://")) {
            value = value.substring("ndi://".length());
        }

        boolean urlOnly = false;
        Matcher matcher = URL_ONLY.matcher(value);
        if (matcher.matches()) {
            urlOnly = true;
        }

        String display = value;
        String url = urlOnly ? value : "";
        SourceStore.Entry entry = store.addManual(display, url, urlOnly);
        if (open) {
            openSource(entry, urlOnly);
        } else {
            Ui.toast(this, "Saved to cache");
        }
        return entry;
    }

    private void showSettingsDialog() {
        ScrollView scroll = new ScrollView(this);
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(Ui.dp(this, 20), Ui.dp(this, 10), Ui.dp(this, 20), Ui.dp(this, 10));
        scroll.addView(container);

        CheckBox local = new CheckBox(this);
        local.setText("Show sources on this device");
        local.setTextColor(Ui.TEXT);
        local.setChecked(showLocal);
        container.addView(local);

        container.addView(Ui.text(this, "Discovery groups", 12, Ui.MUTED, false));
        EditText groupsField = new EditText(this);
        groupsField.setSingleLine(true);
        groupsField.setHint("comma separated, optional");
        groupsField.setText(groups);
        groupsField.setTextColor(Ui.TEXT);
        groupsField.setHintTextColor(Ui.FAINT);
        container.addView(groupsField);

        container.addView(Ui.text(this, "Extra IP addresses", 12, Ui.MUTED, false));
        EditText extraField = new EditText(this);
        extraField.setSingleLine(true);
        extraField.setHint("host1,host2, optional");
        extraField.setText(extraIps);
        extraField.setTextColor(Ui.TEXT);
        extraField.setHintTextColor(Ui.FAINT);
        container.addView(extraField);

        container.addView(Ui.text(this, "Receiver format", 12, Ui.MUTED, false));
        Spinner formatSpinner = new Spinner(this);
        ArrayAdapter<String> formatAdapter = new ArrayAdapter<>(this,
                android.R.layout.simple_spinner_item,
                new String[]{"RGBA (recommended)", "BGRA", "UYVY", "Fastest (auto)"});
        formatAdapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        formatSpinner.setAdapter(formatAdapter);
        formatSpinner.setSelection(Math.max(0, Math.min(3, colorFormat)));
        container.addView(formatSpinner);

        container.addView(Ui.text(this, "Bandwidth", 12, Ui.MUTED, false));
        Spinner bandwidthSpinner = new Spinner(this);
        ArrayAdapter<String> bandwidthAdapter = new ArrayAdapter<>(this,
                android.R.layout.simple_spinner_item,
                new String[]{"Highest", "Lowest"});
        bandwidthAdapter.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        bandwidthSpinner.setAdapter(bandwidthAdapter);
        bandwidthSpinner.setSelection(bandwidth == 1 ? 1 : 0);
        container.addView(bandwidthSpinner);

        AlertDialog dialog = new AlertDialog.Builder(this)
                .setTitle("Settings")
                .setView(scroll)
                .setPositiveButton("Save", (d, which) -> {
                    boolean discoveryChanged = showLocal != local.isChecked()
                            || !groups.equals(groupsField.getText().toString())
                            || !extraIps.equals(extraField.getText().toString());
                    showLocal = local.isChecked();
                    groups = groupsField.getText().toString().trim();
                    extraIps = extraField.getText().toString().trim();
                    colorFormat = formatSpinner.getSelectedItemPosition();
                    bandwidth = bandwidthSpinner.getSelectedItemPosition();
                    saveSettings();
                    if (discoveryChanged) {
                        restartDiscovery();
                    }
                })
                .setNeutralButton("Clear cache", null)
                .setNegativeButton("Cancel", null)
                .create();
        dialog.setOnShowListener(ignored -> dialog
                .getButton(AlertDialog.BUTTON_NEUTRAL)
                .setOnClickListener(v -> confirmClearCache()));
        dialog.show();
    }

    private void confirmClearCache() {
        new AlertDialog.Builder(this)
                .setTitle("Clear cached sources?")
                .setMessage("Discovered sources will return on the next scan. "
                        + "Manual entries will be removed.")
                .setPositiveButton("Clear", (dialog, which) -> {
                    store.clear();
                    refreshList();
                })
                .setNegativeButton("Cancel", null)
                .show();
    }

    private void showAboutDialog() {
        new Thread(() -> {
            String runtimeJson;
            try {
                runtimeJson = NdiDiscovery.runtimeInfo();
            } catch (Throwable error) {
                runtimeJson = "{\"error\":\"" + error.getClass().getSimpleName() + "\"}";
            }
            final String json = runtimeJson;
            runOnUiThread(() -> showAboutText(json));
        }, "ndi-runtime-info").start();
    }

    private void showAboutText(String runtimeJson) {
        String version = "unknown";
        try {
            version = getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (Exception ignored) {
        }

        String runtime = "unknown";
        String api = "unknown";
        String hx = "unknown";
        String protocol = "NDI";
        try {
            JSONObject object = new JSONObject(runtimeJson);
            runtime = object.optString("version", runtime);
            api = object.optString("api", api);
            hx = object.optString("hx", hx);
            protocol = object.optString("protocol", protocol);
            if (object.has("error")) {
                runtime = "NDI unavailable: " + object.optString("error");
            }
        } catch (Exception ignored) {
        }

        String message = "NDI Viewer " + version + "\n\n"
                + "Runtime\n"
                + "  " + runtime + "\n"
                + "  API: NDI " + api + "\n"
                + "  " + hx + "\n"
                + "  " + protocol + "\n\n"
                + "Cache\n"
                + "  " + store.cachedCount() + " source(s) remembered\n\n"
                + "The NDI runtime is proprietary software from Vizrt/NDI. "
                + "This app bundles the runtime for development/testing; "
                + "distribute it only under a valid NDI licence.";

        new AlertDialog.Builder(this)
                .setTitle("About NDI Viewer")
                .setMessage(message)
                .setPositiveButton("OK", null)
                .show();
    }

    private void loadSettings() {
        SharedPreferences preferences = getSharedPreferences(PREFS, MODE_PRIVATE);
        showLocal = preferences.getBoolean(P_SHOW_LOCAL, true);
        groups = preferences.getString(P_GROUPS, "");
        extraIps = preferences.getString(P_EXTRA_IPS, "");
        colorFormat = preferences.getInt(P_COLOR_FORMAT, 0);
        bandwidth = preferences.getInt(P_BANDWIDTH, 0);
    }

    private void saveSettings() {
        getSharedPreferences(PREFS, MODE_PRIVATE)
                .edit()
                .putBoolean(P_SHOW_LOCAL, showLocal)
                .putString(P_GROUPS, groups)
                .putString(P_EXTRA_IPS, extraIps)
                .putInt(P_COLOR_FORMAT, colorFormat)
                .putInt(P_BANDWIDTH, bandwidth)
                .apply();
    }
}
