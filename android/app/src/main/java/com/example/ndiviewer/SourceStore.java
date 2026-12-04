package com.example.ndiviewer;

import android.content.Context;
import android.content.SharedPreferences;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Persistent source cache. Discovered sources are updated continuously; sources
 * that disappear stay in the cache so they can be selected again quickly.
 */
public final class SourceStore {
    public static final class Entry {
        public String name = "";
        public String url = "";
        public long lastSeen;
        public boolean manual;
        public boolean urlOnly;
        public boolean live;
        public boolean discovered;

        public Entry copy() {
            Entry copy = new Entry();
            copy.name = name;
            copy.url = url;
            copy.lastSeen = lastSeen;
            copy.manual = manual;
            copy.urlOnly = urlOnly;
            copy.live = live;
            copy.discovered = discovered;
            return copy;
        }
    }

    private static final String PREFS = "ndi_viewer_sources";
    private static final String KEY_SOURCES = "sources_v1";

    private final SharedPreferences preferences;
    private final Map<String, Entry> entries = new LinkedHashMap<>();
    private long lastSave;

    public SourceStore(Context context) {
        preferences = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        load();
    }

    private synchronized void load() {
        String raw = preferences.getString(KEY_SOURCES, "");
        if (raw == null || raw.isEmpty()) {
            return;
        }
        try {
            JSONArray array = new JSONArray(raw);
            for (int i = 0; i < array.length(); i++) {
                JSONObject object = array.optJSONObject(i);
                if (object == null) {
                    continue;
                }
                Entry entry = new Entry();
                entry.name = object.optString("name", "");
                entry.url = object.optString("url", "");
                entry.lastSeen = object.optLong("last_seen", 0);
                entry.manual = object.optBoolean("manual", false);
                entry.urlOnly = object.optBoolean("url_only", false);
                if (!entry.name.isEmpty()) {
                    entries.put(entry.name, entry);
                }
            }
        } catch (Exception ignored) {
            // Corrupt cache; start fresh.
            entries.clear();
        }
    }

    private synchronized void save(boolean force) {
        long now = System.currentTimeMillis();
        if (!force && now - lastSave < 10_000) {
            return;
        }
        lastSave = now;
        JSONArray array = new JSONArray();
        for (Entry entry : entries.values()) {
            JSONObject object = new JSONObject();
            try {
                object.put("name", entry.name);
                object.put("url", entry.url);
                object.put("last_seen", entry.lastSeen);
                object.put("manual", entry.manual);
                object.put("url_only", entry.urlOnly);
                array.put(object);
            } catch (Exception ignored) {
            }
        }
        preferences.edit().putString(KEY_SOURCES, array.toString()).apply();
    }

    /**
     * Replace the live set with a discovery poll result. The result is an
     * alternating name, URL array produced by the native finder.
     */
    public synchronized void updateDiscovered(String[] pairs) {
        java.util.HashSet<String> previousLive = new java.util.HashSet<>();
        for (Entry entry : entries.values()) {
            if (entry.live) {
                previousLive.add(entry.name);
                entry.live = false;
            }
        }

        boolean changed = false;
        long now = System.currentTimeMillis();
        if (pairs != null) {
            for (int i = 0; i + 1 < pairs.length; i += 2) {
                String name = pairs[i];
                String url = pairs[i + 1];
                if (name == null || name.isEmpty()) {
                    continue;
                }
                Entry entry = entries.get(name);
                if (entry == null) {
                    entry = new Entry();
                    entry.name = name;
                    entries.put(name, entry);
                    changed = true;
                }
                if (url != null && !url.isEmpty() && !url.equals(entry.url)) {
                    entry.url = url;
                    changed = true;
                }
                entry.lastSeen = now;
                entry.live = true;
                entry.discovered = true;
            }
        }

        java.util.HashSet<String> currentLive = new java.util.HashSet<>();
        for (Entry entry : entries.values()) {
            if (entry.live) {
                currentLive.add(entry.name);
            }
        }
        if (!currentLive.equals(previousLive)) {
            changed = true;
        }

        save(changed);
    }

    public synchronized Entry addManual(String displayName, String url, boolean urlOnly) {
        Entry entry = entries.get(displayName);
        if (entry == null) {
            entry = new Entry();
            entry.name = displayName;
            entries.put(displayName, entry);
        }
        entry.url = url == null ? "" : url;
        entry.manual = true;
        entry.urlOnly = urlOnly;
        entry.lastSeen = System.currentTimeMillis();
        save(true);
        return entry;
    }

    public synchronized void remove(String name) {
        if (entries.remove(name) != null) {
            save(true);
        }
    }

    public synchronized void clear() {
        entries.clear();
        save(true);
    }

    public synchronized int cachedCount() {
        return entries.size();
    }

    public synchronized List<Entry> snapshot() {
        List<Entry> result = new ArrayList<>(entries.size());
        for (Entry entry : entries.values()) {
            result.add(entry.copy());
        }
        Collections.sort(result, new Comparator<Entry>() {
            @Override
            public int compare(Entry left, Entry right) {
                if (left.live != right.live) {
                    return left.live ? -1 : 1;
                }
                if (left.lastSeen != right.lastSeen) {
                    return Long.compare(right.lastSeen, left.lastSeen);
                }
                return left.name.compareToIgnoreCase(right.name);
            }
        });
        return result;
    }
}
