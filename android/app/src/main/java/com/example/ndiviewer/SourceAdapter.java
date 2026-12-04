package com.example.ndiviewer;

import android.content.Context;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/** List adapter for live and cached NDI sources. */
final class SourceAdapter extends BaseAdapter {
    private static final class Row {
        View dot;
        TextView name;
        TextView detail;
        TextView url;
    }

    private final Context context;
    private final int padding;
    private final int dotSize;
    private final int dotMargin;
    private final List<SourceStore.Entry> all = new ArrayList<>();
    private final List<SourceStore.Entry> filtered = new ArrayList<>();
    private String filter = "";

    SourceAdapter(Context context) {
        this.context = context;
        this.padding = Ui.dp(context, 14);
        this.dotSize = Ui.dp(context, 10);
        this.dotMargin = Ui.dp(context, 12);
    }

    void setEntries(List<SourceStore.Entry> entries) {
        all.clear();
        all.addAll(entries);
        applyFilter();
    }

    void setFilter(String text) {
        filter = text == null ? "" : text.trim().toLowerCase(Locale.ROOT);
        applyFilter();
    }

    private void applyFilter() {
        filtered.clear();
        if (filter.isEmpty()) {
            filtered.addAll(all);
        } else {
            for (SourceStore.Entry entry : all) {
                if (entry.name.toLowerCase(Locale.ROOT).contains(filter)
                        || entry.url.toLowerCase(Locale.ROOT).contains(filter)) {
                    filtered.add(entry);
                }
            }
        }
        notifyDataSetChanged();
    }

    @Override
    public int getCount() {
        return filtered.size();
    }

    @Override
    public SourceStore.Entry getItem(int position) {
        return filtered.get(position);
    }

    @Override
    public long getItemId(int position) {
        return getItem(position).name.hashCode();
    }

    @Override
    public View getView(int position, View convertView, ViewGroup parent) {
        Row row;
        if (convertView == null) {
            LinearLayout layout = new LinearLayout(context);
            layout.setOrientation(LinearLayout.HORIZONTAL);
            layout.setGravity(Gravity.CENTER_VERTICAL);
            layout.setPadding(padding, Ui.dp(context, 10), padding, Ui.dp(context, 10));

            row = new Row();
            row.dot = new View(context);
            LinearLayout.LayoutParams dotParams =
                    new LinearLayout.LayoutParams(dotSize, dotSize);
            dotParams.rightMargin = dotMargin;
            row.dot.setLayoutParams(dotParams);

            LinearLayout column = new LinearLayout(context);
            column.setOrientation(LinearLayout.VERTICAL);

            row.name = Ui.text(context, "", 16, Ui.TEXT, true);
            row.name.setSingleLine(true);
            row.name.setEllipsize(TextUtils.TruncateAt.END);

            row.detail = Ui.text(context, "", 12, Ui.MUTED, false);
            row.detail.setSingleLine(true);
            row.detail.setEllipsize(TextUtils.TruncateAt.END);
            row.detail.setPadding(0, Ui.dp(context, 2), 0, 0);

            row.url = Ui.text(context, "", 11, Ui.FAINT, false);
            row.url.setSingleLine(true);
            row.url.setEllipsize(TextUtils.TruncateAt.MIDDLE);
            row.url.setPadding(0, Ui.dp(context, 2), 0, 0);

            column.addView(row.name);
            column.addView(row.detail);
            column.addView(row.url);

            layout.addView(row.dot);
            layout.addView(column, new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            layout.setTag(row);
            convertView = layout;
        } else {
            row = (Row) convertView.getTag();
        }

        SourceStore.Entry entry = getItem(position);
        row.name.setText(entry.name);
        row.dot.setBackground(Ui.circle(entry.live ? Ui.GREEN : Ui.AMBER));

        StringBuilder detail = new StringBuilder();
        if (entry.live) {
            detail.append("Live");
        } else {
            detail.append("Cached");
        }
        if (entry.manual) {
            detail.append(" • manual");
        }
        if (!entry.live) {
            detail.append(" • seen ").append(Ui.relativeTime(entry.lastSeen));
        }
        row.detail.setText(detail.toString());
        row.detail.setTextColor(entry.live ? Ui.GREEN : (entry.manual ? Ui.AMBER : Ui.MUTED));

        if (!entry.url.isEmpty() && !entry.url.equals(entry.name)) {
            row.url.setText(entry.url);
            row.url.setVisibility(View.VISIBLE);
        } else {
            row.url.setVisibility(View.GONE);
        }
        return convertView;
    }
}
