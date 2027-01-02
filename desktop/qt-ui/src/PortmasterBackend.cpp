#include <QSysInfo>
#include "PortmasterBackend.h"

#include <QApplication>
#include <QClipboard>
#include <QCoreApplication>
#include <QDateTime>
#include <QDesktopServices>
#include <QDir>
#include <QDirIterator>
#include <QFile>
#include <QFileInfo>
#include <QGuiApplication>
#include <QHostAddress>
#include <QIcon>
#include <QJsonArray>
#include <QJsonDocument>
#include <QMenu>
#include <QMutexLocker>
#include <QPainter>
#include <QPixmap>
#include <QPointer>
#include <QPolygon>
#include <QProcess>
#include <QRegularExpression>
#include <QSettings>
#include <QStandardPaths>
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
#include <QStyleHints>
#endif
#include <QTextStream>
#include <QTimeZone>
#include <QUrl>
#include <QtMath>
#include <algorithm>
#include <cmath>
#include <utility>

namespace {
double mercatorLatToY(double latDeg) {
    const double clamped = qBound(-60.0, latDeg, 78.0);
    return std::asinh(std::tan(qDegreesToRadians(clamped)));
}

QPointF projectNormalized(double lat, double lon) {
    static const double yMax = mercatorLatToY(78.0);
    static const double yMin = mercatorLatToY(-60.0);
    static const double ySpan = yMax - yMin;
    const double nx = qBound(0.0, (lon + 180.0) / 360.0, 1.0);
    const double ny = qBound(0.0, (yMax - mercatorLatToY(lat)) / ySpan, 1.0);
    return QPointF(nx, ny);
}

QString appAvatarColor(const QString& seed) {
    static const char* kPalette[] = {
        "#d32f2f", "#c2185b", "#7b1fa2", "#512da8", "#303f9f",
        "#1976d2", "#0288d1", "#0097a7", "#00796b", "#388e3c",
        "#689f38", "#827717", "#f57f17", "#ef6c00", "#d84315",
        "#5d4037", "#455a64", "#283593", "#00695c"
    };
    quint32 sum = 0;
    for (const QChar ch : seed) sum += ch.unicode();
    return QLatin1String(kPalette[sum % 19]);
}

QString extractParentDirQt(const QString& path) {
    QString norm = path.trimmed();
    norm.replace(QLatin1Char('\\'), QLatin1Char('/'));
    const int idx = norm.lastIndexOf(QLatin1Char('/'));
    return idx > 0 ? norm.left(idx) : QString();
}

QString hashDirColorQt(const QString& dir) {
    if (dir.isEmpty()) return QStringLiteral("transparent");
    static const char* kDirPalette[] = {
        "#5b8def", "#4ca888", "#b8864b", "#9575cd",
        "#4da6b8", "#c46d6d", "#7f9a5b", "#7e8aa2"
    };
    quint32 h = 2166136261u;
    const QString lower = dir.toLower();
    for (const QChar ch : lower) {
        h ^= ch.unicode();
        h *= 16777619u;
    }
    return QLatin1String(kDirPalette[h % 8]);
}

struct QtThemeSpec {
    const char* id;
    const char* label;
    bool isLight;
    const char* bg;
    const char* surface;
    const char* surfaceAlt;
    const char* card;
    const char* cardHover;
    const char* border;
    const char* borderStrong;
    const char* textPrimary;
    const char* textSecondary;
    const char* textMuted;
    const char* accent;
    const char* accentBg;
    const char* inputBg;
};

const QtThemeSpec kQtThemes[] = {
    {"default-dark",    "Default Dark",    false, "#121213", "#1b1b1d", "#161618", "#1d1d20", "#27272c", "#26262b", "#3a3a42", "#ffffff", "#ababab", "#76767e", "#4e97fa", "#1c3354", "#121213"},
    {"one-dark",        "One Dark Pro",    false, "#1e222a", "#23272e", "#21252b", "#282c34", "#313640", "#353b45", "#4b5263", "#e5e9f0", "#abb2bf", "#7f848e", "#61afef", "#243b55", "#1b1f27"},
    {"dracula",         "Dracula",         false, "#21222c", "#262835", "#242632", "#282a36", "#343746", "#3e4254", "#525770", "#f8f8f2", "#c4c8da", "#8b94b8", "#8be9fd", "#294152", "#1c1d26"},
    {"tokyo-night",     "Tokyo Night",     false, "#16161e", "#1a1b26", "#181924", "#1f2335", "#292e42", "#2f3549", "#414868", "#c0caf5", "#a9b1d6", "#787c99", "#7aa2f7", "#233252", "#14141b"},
    {"nord",            "Nord",            false, "#2e3440", "#333a47", "#303744", "#3b4252", "#434c5e", "#4c566a", "#5e6a82", "#eceff4", "#d8dee9", "#9ea8ba", "#88c0d0", "#2f4759", "#282d38"},
    {"monokai",         "Monokai",         false, "#1e1f1c", "#242520", "#21221e", "#272822", "#34352c", "#3e4036", "#57594b", "#f8f8f2", "#c4c4bc", "#90908a", "#66d9ef", "#23424a", "#191a17"},
};

QVariantMap buildThemeMap(const QString& themeId, QString* resolvedId = nullptr) {
    const QtThemeSpec* found = &kQtThemes[0];
    for (const auto& spec : kQtThemes) {
        if (themeId == QLatin1String(spec.id)) {
            found = &spec;
            break;
        }
    }
    if (resolvedId) *resolvedId = QLatin1String(found->id);
    return QVariantMap{
        {QStringLiteral("id"), QLatin1String(found->id)},
        {QStringLiteral("label"), QLatin1String(found->label)},
        {QStringLiteral("isLight"), found->isLight},
        {QStringLiteral("bg"), QLatin1String(found->bg)},
        {QStringLiteral("surface"), QLatin1String(found->surface)},
        {QStringLiteral("surfaceAlt"), QLatin1String(found->surfaceAlt)},
        {QStringLiteral("card"), QLatin1String(found->card)},
        {QStringLiteral("cardHover"), QLatin1String(found->cardHover)},
        {QStringLiteral("border"), QLatin1String(found->border)},
        {QStringLiteral("borderStrong"), QLatin1String(found->borderStrong)},
        {QStringLiteral("textPrimary"), QLatin1String(found->textPrimary)},
        {QStringLiteral("textSecondary"), QLatin1String(found->textSecondary)},
        {QStringLiteral("textMuted"), QLatin1String(found->textMuted)},
        {QStringLiteral("accent"), QLatin1String(found->accent)},
        {QStringLiteral("accentBg"), QLatin1String(found->accentBg)},
        {QStringLiteral("inputBg"), QLatin1String(found->inputBg)},
    };
}

QString localizeChoiceName(const QString& rawName, const QString& val, bool ru) {
    if (!ru) return rawName;
    if (val == QLatin1String("permit") || rawName == QLatin1String("Allow")) return QStringLiteral("Разрешить");
    if (val == QLatin1String("block") || rawName == QLatin1String("Block")) return QStringLiteral("Блокировать");
    if (val == QLatin1String("ask") || rawName == QLatin1String("Prompt")) return QStringLiteral("Запрашивать");
    if (val == QLatin1String("angular")) return QStringLiteral("Angular (Веб-интерфейс)");
    if (val == QLatin1String("rust-wasm")) return QStringLiteral("Rust WASM (Лёгкий веб)");
    if (val == QLatin1String("qt")) return QStringLiteral("Qt 6 Native (Без браузера)");
    if (val.isEmpty() && rawName.startsWith(QLatin1String("Auto-detect"))) return QStringLiteral("Автопоиск (рекомендуется)");
    return rawName;
}

QStringList moveArrayElement(const QJsonArray& arr, int index, int delta) {
    QStringList list;
    for (const auto& v : arr) list << v.toString();
    const int target = index + delta;
    if (index >= 0 && index < list.size() && target >= 0 && target < list.size() && delta != 0) {
        list.swapItemsAt(index, target);
    }
    return list;
}
struct CountryCenter { const char* code; double lat; double lon; };
static const CountryCenter kCountryCenters[] = {
    {"AD", 42.54, 1.58}, {"AE", 23.42, 53.85}, {"AL", 41.15, 20.17}, {"AM", 40.07, 45.04},
    {"AR", -38.42, -63.62}, {"AT", 47.52, 14.55}, {"AU", -25.27, 133.78}, {"AZ", 40.14, 47.58},
    {"BA", 43.92, 17.68}, {"BE", 50.50, 4.47}, {"BG", 42.73, 25.49}, {"BH", 26.07, 50.55},
    {"BR", -14.24, -51.93}, {"BY", 53.71, 27.95}, {"CA", 56.13, -106.35}, {"CH", 46.82, 8.23},
    {"CL", -35.68, -71.54}, {"CN", 35.86, 104.20}, {"CO", 4.57, -74.30}, {"CR", 9.75, -83.75},
    {"CY", 35.13, 33.43}, {"CZ", 49.82, 15.47}, {"DE", 51.17, 10.45}, {"DK", 56.26, 9.50},
    {"DO", 18.74, -70.16}, {"DZ", 28.03, 1.66}, {"EC", -1.83, -78.18}, {"EE", 58.60, 25.01},
    {"EG", 26.82, 30.80}, {"ES", 40.46, -3.75}, {"FI", 61.92, 25.75}, {"FR", 46.23, 2.21},
    {"GB", 54.00, -2.00}, {"UK", 54.00, -2.00}, {"GE", 42.32, 43.36}, {"GR", 39.07, 21.82},
    {"HK", 22.32, 114.17}, {"HR", 45.10, 15.20}, {"HU", 47.16, 19.50}, {"ID", -2.55, 118.02},
    {"IE", 53.41, -8.24}, {"IL", 31.05, 34.85}, {"IN", 20.59, 78.96}, {"IQ", 33.22, 43.68},
    {"IR", 32.43, 53.69}, {"IS", 64.96, -19.02}, {"IT", 41.87, 12.57}, {"JP", 36.20, 138.25},
    {"KE", 0.02, 37.91}, {"KG", 41.20, 74.77}, {"KR", 35.91, 127.77}, {"KZ", 48.02, 67.88},
    {"LT", 55.17, 23.88}, {"LU", 49.82, 6.13}, {"LV", 56.95, 24.11}, {"MD", 47.41, 28.37},
    {"MX", 23.63, -102.55}, {"MY", 4.21, 101.98}, {"NG", 9.08, 8.68}, {"NL", 52.13, 5.29},
    {"NO", 60.47, 8.47}, {"NZ", -40.90, 174.89}, {"PH", 12.88, 121.77}, {"PK", 30.38, 69.35},
    {"PL", 51.92, 19.15}, {"PT", 39.40, -8.22}, {"RO", 45.94, 24.97}, {"RS", 44.02, 21.01},
    {"RU", 61.52, 105.32}, {"SA", 23.89, 45.08}, {"SE", 60.13, 18.64}, {"SG", 1.35, 103.82},
    {"SI", 46.15, 14.99}, {"SK", 48.67, 19.70}, {"TH", 15.87, 100.99}, {"TR", 38.96, 35.24},
    {"TW", 23.70, 120.96}, {"UA", 48.38, 31.17}, {"US", 37.09, -95.71}, {"UZ", 41.38, 64.59},
    {"VN", 14.06, 108.28}, {"ZA", -30.56, 22.94}
};

bool lookupCountry(const QString& code, double& lat, double& lon) {
    const QString up = code.trimmed().toUpper();
    for (const auto& c : kCountryCenters) {
        if (up == QLatin1String(c.code)) {
            lat = c.lat;
            lon = c.lon;
            return true;
        }
    }
    return false;
}

QJsonValue effectiveCfgVal(const QJsonObject& s) {
    if (s.contains(QLatin1String("Value")) && !s.value(QLatin1String("Value")).isNull()) {
        return s.value(QLatin1String("Value"));
    }
    return s.value(QLatin1String("DefaultValue"));
}

bool jsonToBool(const QJsonValue& v, bool fallback = false) {
    if (v.isBool()) return v.toBool();
    if (v.isDouble()) return v.toDouble() != 0.0;
    return fallback;
}

QJsonValue variantToJsonValue(const QVariant& val) {
    if (val.metaType().id() == QMetaType::QStringList) {
        return QJsonArray::fromStringList(val.toStringList());
    }
    return QJsonValue::fromVariant(val);
}

QStringList mergePresetValues(const QJsonArray& cur, const QStringList& values, bool append) {
    QStringList next;
    if (append) {
        for (const auto& v : cur) next << v.toString();
    }
    for (const auto& v : values) {
        if (!next.contains(v)) next << v;
    }
    return next;
}

QString summarizeDnsList(const QStringList& servers, bool ru) {
    if (servers.isEmpty()) return ru ? QStringLiteral("Системный / По умолч.") : QStringLiteral("System / Default");
    const QString first = servers.first();
    QString tag;
    if (first.contains(QLatin1String("cloudflare"), Qt::CaseInsensitive) || first.contains(QLatin1String("1.1.1."))) {
        tag = first.startsWith(QLatin1String("dot://")) ? QStringLiteral("Cloudflare DoT") : QStringLiteral("Cloudflare DoH");
    } else if (first.contains(QLatin1String("quad9"), Qt::CaseInsensitive) || first.contains(QLatin1String("9.9.9.9"))) {
        tag = first.startsWith(QLatin1String("dot://")) ? QStringLiteral("Quad9 DoT") : QStringLiteral("Quad9 DoH");
    } else if (first.contains(QLatin1String("adguard"), Qt::CaseInsensitive) || first.contains(QLatin1String("94.140.14."))) {
        tag = first.startsWith(QLatin1String("dot://")) ? QStringLiteral("AdGuard DoT") : QStringLiteral("AdGuard DoH");
    } else if (first.contains(QLatin1String("mullvad"), Qt::CaseInsensitive)) {
        tag = QStringLiteral("Mullvad DoH");
    } else {
        QUrl u(first);
        tag = !u.host().isEmpty() ? u.host() : first.left(24);
    }
    if (servers.size() > 1) {
        return QStringLiteral("%1 (+%2)").arg(tag).arg(servers.size() - 1);
    }
    return tag;
}

QString formatSettingDisplay(const QJsonValue& v, int optType, const QVariantList& choices, bool ru) {
    if (optType == 4) {
        return jsonToBool(v) ? (ru ? QStringLiteral("Вкл") : QStringLiteral("On"))
                             : (ru ? QStringLiteral("Выкл") : QStringLiteral("Off"));
    }
    if (v.isArray()) {
        const auto arr = v.toArray();
        if (arr.isEmpty()) return ru ? QStringLiteral("Пусто (0)") : QStringLiteral("Empty (0)");
        if (arr.size() == 1) return arr.first().toString();
        return QStringLiteral("%1 (%2)").arg(arr.first().toString()).arg(arr.size());
    }
    QString raw = v.isDouble() ? QString::number(static_cast<qint64>(v.toDouble())) : v.toString();
    for (const auto& chv : choices) {
        const auto m = chv.toMap();
        if (m.value(QStringLiteral("Value")).toString() == raw) {
            QString name = m.value(QStringLiteral("Name")).toString();
            if (!name.isEmpty()) return name;
        }
    }
    return raw.isEmpty() ? QStringLiteral("-") : raw;
}

void sortSettingsByOrder(QVariantList& list) {
    std::sort(list.begin(), list.end(), [](const QVariant& a, const QVariant& b) {
        const auto ma = a.toMap();
        const auto mb = b.toMap();
        int oa = ma.value(QStringLiteral("order"), 9999).toInt();
        int ob = mb.value(QStringLiteral("order"), 9999).toInt();
        if (oa != ob) return oa < ob;
        return ma.value(QStringLiteral("key")).toString() < mb.value(QStringLiteral("key")).toString();
    });
}

// Portmaster stores app Config both flat ("spn/use") and nested ({"spn":{"use":...}}).
QJsonValue readProfileCfg(const QJsonObject& cfg, const QString& path) {
    if (cfg.contains(path)) {
        const QJsonValue direct = cfg.value(path);
        if (!direct.isUndefined()) return direct;
    }
    const QStringList parts = path.split('/');
    QJsonValue cur(cfg);
    for (const QString& part : parts) {
        if (!cur.isObject()) return QJsonValue::Undefined;
        cur = cur.toObject().value(part);
        if (cur.isUndefined()) return QJsonValue::Undefined;
    }
    return cur;
}

void writeProfileCfg(QJsonObject& cfg, const QString& path, const QJsonValue& value) {
    if (value.isUndefined() || value.isNull() || path.contains('/')) {
        cfg.remove(path);
    }
    const QStringList parts = path.split('/');
    if (parts.isEmpty()) return;

    auto setRec = [&](auto& self, QJsonObject& obj, int idx) -> void {
        const QString& part = parts[idx];
        if (idx == parts.size() - 1) {
            if (value.isUndefined() || value.isNull()) obj.remove(part);
            else obj.insert(part, value);
            return;
        }
        QJsonValue sub = obj.value(part);
        if (!sub.isObject()) {
            if (value.isUndefined() || value.isNull()) return;
            QJsonObject child;
            self(self, child, idx + 1);
            obj.insert(part, child);
            return;
        }
        QJsonObject child = sub.toObject();
        self(self, child, idx + 1);
        if (child.isEmpty() && (value.isUndefined() || value.isNull())) obj.remove(part);
        else obj.insert(part, child);
    };
    setRec(setRec, cfg, 0);
}

QString protoNameFromVal(const QJsonValue& v) {
    if (v.isString()) return v.toString().toUpper();
    switch (v.toInt(-1)) {
        case 6: return QStringLiteral("TCP");
        case 17: return QStringLiteral("UDP");
        case 1: return QStringLiteral("ICMP");
        case 58: return QStringLiteral("ICMPv6");
        case 2: return QStringLiteral("IGMP");
        default: return v.toInt(0) > 0 ? QString::number(v.toInt()) : QString();
    }
}

QString verdictSlugFromVal(const QJsonValue& v, bool tunneled) {
    if (v.isString()) {
        QString s = v.toString().toLower();
        return s.isEmpty() ? (tunneled ? QStringLiteral("tunneled") : QStringLiteral("accept")) : s;
    }
    switch (v.toInt(-1)) {
        case 0:
        case 1: return QStringLiteral("ask");
        case 2: return tunneled ? QStringLiteral("tunneled") : QStringLiteral("accept");
        case 3: return QStringLiteral("block");
        case 4: return QStringLiteral("drop");
        case 5: return QStringLiteral("dns");
        case 6: return QStringLiteral("tunneled");
        case 7: return QStringLiteral("failed");
        case 8: return QStringLiteral("splittun");
        default: return QStringLiteral("accept");
    }
}

QString scopeSlugFromVal(const QJsonValue& v) {
    if (v.isString()) return v.toString().toLower();
    switch (v.toInt(-1)) {
        case 0:
        case 1: return QStringLiteral("local");
        case 2:
        case 3:
        case -2:
        case -3: return QStringLiteral("lan");
        default: return QStringLiteral("internet");
    }
}

QString formatBytesStatic(qint64 bytes) {
    if (bytes >= 1024LL * 1024 * 1024) return QStringLiteral("%1 GB").arg(bytes / (1024.0 * 1024.0 * 1024.0), 0, 'f', 2);
    if (bytes >= 1024LL * 1024) return QStringLiteral("%1 MB").arg(bytes / (1024.0 * 1024.0), 0, 'f', 1);
    if (bytes >= 1024) return QStringLiteral("%1 KB").arg(bytes / 1024.0, 0, 'f', 0);
    return QStringLiteral("%1 B").arg(bytes);
}

bool isKnownDnsResolverIp(const QString& ip) {
    static const QSet<QString> kIps = {
        QStringLiteral("9.9.9.9"), QStringLiteral("9.9.9.10"), QStringLiteral("9.9.9.11"),
        QStringLiteral("149.112.112.112"), QStringLiteral("149.112.112.11"), QStringLiteral("149.112.112.10"),
        QStringLiteral("1.1.1.1"), QStringLiteral("1.0.0.1"), QStringLiteral("1.1.1.2"), QStringLiteral("1.0.0.2"),
        QStringLiteral("8.8.8.8"), QStringLiteral("8.8.4.4"),
        QStringLiteral("94.140.14.14"), QStringLiteral("94.140.15.15"),
        QStringLiteral("2606:4700:4700::1111"), QStringLiteral("2606:4700:4700::1001"),
        QStringLiteral("2620:fe::fe"), QStringLiteral("2620:fe::9"),
        QStringLiteral("2001:4860:4860::8888"), QStringLiteral("2001:4860:4860::8844"),
    };
    return kIps.contains(ip);
}

bool isKnownDohDomain(const QString& domain) {
    if (domain.isEmpty()) return false;
    QString d = domain.toLower();
    while (d.endsWith('.')) d.chop(1);
    return d == QLatin1String("dns.quad9.net") || d == QLatin1String("cloudflare-dns.com")
        || d == QLatin1String("mozilla.cloudflare-dns.com") || d == QLatin1String("dns.google")
        || d == QLatin1String("dns.adguard-dns.com") || d == QLatin1String("dns.nextdns.io")
        || d == QLatin1String("dns.mullvad.net") || d == QLatin1String("freedns.controld.com")
        || d.startsWith(QLatin1String("doh."));
}

bool isDnsNoiseConn(const ConnRecord& c) {
    if (c.port == 53 || c.port == 853 || c.port == 5353) return true;
    if (c.connType == QLatin1String("dns")) return true;
    if (c.profileKey.endsWith(QLatin1String("_system-resolver"))) return true;
    if (c.profileKey.endsWith(QLatin1String("_portmaster")) &&
        (c.internal || c.domain.isEmpty() || isKnownDnsResolverIp(c.ip))) {
        return true;
    }
    if ((c.port == 443 || c.port == 853) && (isKnownDnsResolverIp(c.ip) || isKnownDohDomain(c.domain))) {
        return true;
    }
    return false;
}

QString formatConnTime(qint64 startedTs) {
    if (startedTs <= 0) return QStringLiteral("—");
    const QDateTime dt = QDateTime::fromSecsSinceEpoch(startedTs);
    if (!dt.isValid()) return QStringLiteral("—");
    if (dt.date() == QDate::currentDate()) {
        return dt.toString(QStringLiteral("HH:mm:ss"));
    }
    return dt.toString(QStringLiteral("dd.MM HH:mm"));
}

QString formatConnFullTime(qint64 startedTs) {
    if (startedTs <= 0) return QStringLiteral("—");
    const QDateTime dt = QDateTime::fromSecsSinceEpoch(startedTs);
    if (!dt.isValid()) return QStringLiteral("—");
    return dt.toString(QStringLiteral("yyyy-MM-dd HH:mm:ss"));
}

bool isLocalhostConn(const ConnRecord& c) {
    return c.scope.contains(QLatin1String("local"))
        || c.ip == QLatin1String("127.0.0.1")
        || c.ip == QLatin1String("::1")
        || c.ip == QLatin1String("::")
        || c.ip.startsWith(QLatin1String("127."));
}

ConnRecord normalizeConnRecord(const QJsonObject& raw, bool session) {
    // Handles both HTTP SQLite rows (snake_case) and live WS runtime:netquery/data/ (PascalCase).
    auto pick = [&](const char* snake, const char* pascal) -> QJsonValue {
        if (raw.contains(QLatin1String(snake))) return raw.value(QLatin1String(snake));
        if (raw.contains(QLatin1String(pascal))) return raw.value(QLatin1String(pascal));
        return QJsonValue::Undefined;
    };
    const bool tunneled = pick("tunneled", "Tunneled").toBool(false);
    QJsonValue vVal = raw.contains(QLatin1String("verdict"))
                          ? raw.value(QLatin1String("verdict"))
                          : raw.value(QLatin1String("ActiveVerdict"));
    const QString verdict = verdictSlugFromVal(vVal, tunneled);

    const QJsonObject extra = pick("extra_data", "ExtraData").toObject();
    QString reason = raw.value(QLatin1String("verdict_reason")).toString();
    QString reasonOptionKey;
    QJsonValue rObj = extra.contains(QLatin1String("reason"))
                          ? extra.value(QLatin1String("reason"))
                          : extra.value(QLatin1String("Reason"));
    if (rObj.isObject()) {
        const auto ro = rObj.toObject();
        if (reason.isEmpty()) reason = ro.value(QLatin1String("Msg")).toString();
        reasonOptionKey = ro.value(QLatin1String("OptionKey")).toString();
    }
    if (reasonOptionKey.isEmpty()) {
        reasonOptionKey = pick("reason_option_key", "ReasonOptionKey").toString();
    }

    QStringList listsOut;
    auto collectLists = [&](const QJsonValue& v) {
        if (v.isArray()) {
            for (const auto& item : v.toArray()) {
                const QString s = item.toString().trimmed();
                if (!s.isEmpty() && !listsOut.contains(s)) listsOut.append(s);
            }
        } else if (v.isString()) {
            for (const QString& part : v.toString().split(',', Qt::SkipEmptyParts)) {
                const QString s = part.trimmed();
                if (!s.isEmpty() && !listsOut.contains(s)) listsOut.append(s);
            }
        }
    };
    collectLists(extra.value(QLatin1String("blockedByLists")));
    collectLists(extra.value(QLatin1String("lists")));
    collectLists(pick("filter_lists", "FilterLists"));

    const QString profRaw = pick("profile", "ProfileID").toString();
    QString dbKey;
    if (!profRaw.isEmpty()) {
        dbKey = profRaw.startsWith(QLatin1String("core:"))
                    ? profRaw
                    : QStringLiteral("core:profiles/%1").arg(profRaw.contains('/') ? profRaw : QStringLiteral("local/") + profRaw);
    }

    auto parseTs = [](const QJsonValue& val) -> qint64 {
        if (val.isString()) {
            QDateTime dt = QDateTime::fromString(val.toString(), Qt::ISODateWithMs);
            if (!dt.isValid()) dt = QDateTime::fromString(val.toString(), Qt::ISODate);
            if (dt.isValid()) {
                if (dt.timeSpec() == Qt::LocalTime) dt.setTimeZone(QTimeZone::utc());
                return dt.toSecsSinceEpoch();
            }
        } else if (val.isDouble()) {
            qint64 rawTs = static_cast<qint64>(val.toDouble(0));
            return (rawTs > 100000000000LL) ? (rawTs / 1000) : rawTs;
        }
        return 0;
    };

    const qint64 startedTs = parseTs(pick("started", "Started"));
    const qint64 endedTs = parseTs(pick("ended", "Ended"));

    const qint64 rx = static_cast<qint64>(pick("bytes_received", "BytesReceived").toDouble(0));
    const qint64 tx = static_cast<qint64>(pick("bytes_sent", "BytesSent").toDouble(0));

    ConnRecord rec;
    rec.id = pick("id", "ID").toString();
    rec.profile = profRaw;
    rec.profileKey = dbKey;
    rec.profileName = pick("profile_name", "ProfileName").toString();
    rec.domain = pick("domain", "Domain").toString();
    rec.ip = pick("remote_ip", "RemoteIP").toString();
    rec.localIp = pick("local_ip", "LocalIP").toString();
    rec.port = pick("remote_port", "RemotePort").toInt();
    rec.localPort = pick("local_port", "LocalPort").toInt();
    rec.asn = pick("asn", "ASN").toInt();
    rec.ipVersion = pick("ip_version", "IPVersion").toInt();
    rec.pid = pick("pid", "PID").toInt();
    if (rec.pid == 0) rec.pid = extra.value(QLatin1String("pid")).toInt();
    rec.processPath = pick("process_path", "ProcessPath").toString();
    if (rec.processPath.isEmpty()) rec.processPath = extra.value(QLatin1String("processPath")).toString();
    rec.proto = protoNameFromVal(pick("ip_protocol", "IPProtocol"));
    rec.direction = pick("direction", "Direction").toString(QStringLiteral("outbound")).toLower();
    rec.scope = scopeSlugFromVal(pick("scope", "Scope"));
    rec.country = pick("country", "Country").toString().trimmed().toUpper();
    rec.asOwner = pick("as_owner", "ASOwner").toString();
    rec.verdict = verdict;
    rec.reason = reason;
    rec.reasonOptionKey = reasonOptionKey;
    rec.filterLists = listsOut.join(QStringLiteral(", "));
    rec.connType = pick("type", "Type").toString().toLower();
    rec.rx = rx;
    rec.tx = tx;
    rec.bytesStr = formatBytesStatic(rx + tx);
    rec.rxStr = formatBytesStatic(rx);
    rec.txStr = formatBytesStatic(tx);
    rec.startedTs = startedTs;
    rec.endedTs = endedTs;
    rec.tunneled = tunneled || verdict == QLatin1String("tunneled");
    rec.active = pick("active", "Active").toBool(false);
    rec.internal = pick("internal", "Internal").toBool(false);
    rec.encrypted = pick("encrypted", "Encrypted").toBool(false);
    rec.session = session;
    return rec;
}

struct ChartSample {
    qint64 ts = 0;
    bool blocked = false;
    bool internet = false;
    qint64 rx = 0;
    qint64 tx = 0;
};

QVariantList buildChartBinsHelper(const QVector<ChartSample>& samples,
                                  bool internetOnly,
                                  bool preferRecentWindow,
                                  qint64 nowSec,
                                  const QHash<qint64, QPair<qint64, qint64>>* liveBwBins = nullptr) {
    constexpr int kBins = 36;
    constexpr qint64 kLiveStepSec = 20; // Fixed 20s wall-clock buckets (36 * 20s = 12 min) prevent edge jitter.
    QVector<int> okBins(kBins, 0);
    QVector<int> blkBins(kBins, 0);
    QVector<qint64> rxBins(kBins, 0);
    QVector<qint64> txBins(kBins, 0);

    const qint64 curLiveBucket = (nowSec / kLiveStepSec) * kLiveStepSec;
    const qint64 liveWinEnd = curLiveBucket + kLiveStepSec;
    const qint64 liveWinStart = liveWinEnd - kBins * kLiveStepSec;

    qint64 minTs = 0;
    qint64 maxTs = 0;
    bool hasRecent = false;
    int filteredCount = 0;
    bool haveTs = false;
    for (const auto& s : samples) {
        if (internetOnly && !s.internet) continue;
        ++filteredCount;
        if (s.ts > 0) {
            if (!haveTs) {
                minTs = maxTs = s.ts;
                haveTs = true;
            } else {
                if (s.ts < minTs) minTs = s.ts;
                if (s.ts > maxTs) maxTs = s.ts;
            }
            if (s.ts >= liveWinStart) hasRecent = true;
        }
    }
    if (liveBwBins && !hasRecent) {
        for (auto it = liveBwBins->cbegin(); it != liveBwBins->cend(); ++it) {
            if (it.key() >= liveWinStart && (it.value().first > 0 || it.value().second > 0)) {
                hasRecent = true;
                break;
            }
        }
    }

    qint64 stepSec = kLiveStepSec;
    qint64 winEnd = liveWinEnd;
    qint64 winStart = liveWinStart;
    if (preferRecentWindow) {
        if (!hasRecent && haveTs) {
            stepSec = 60;
            winEnd = ((maxTs / stepSec) + 1) * stepSec;
            winStart = winEnd - kBins * stepSec;
        }
    } else if (haveTs) {
        const qint64 span = qMax<qint64>(1, maxTs - minTs);
        stepSec = qMax<qint64>(kLiveStepSec, ((span / kBins) / 10 + 1) * 10);
        if (stepSec > 20 && stepSec < 60) stepSec = 60;
        winEnd = ((maxTs / stepSec) + 1) * stepSec;
        winStart = winEnd - kBins * stepSec;
    }

    const qint64 spanSec = kBins * stepSec;
    const QString tsFmt = (spanSec <= 180)
        ? QStringLiteral("HH:mm:ss")
        : (spanSec > 36 * 3600 ? QStringLiteral("MM-dd HH:mm") : QStringLiteral("HH:mm"));

    int sampleIdx = 0;
    for (const auto& s : samples) {
        if (internetOnly && !s.internet) continue;
        int bin = -1;
        if (haveTs && s.ts > 0) {
            if (s.ts < winStart || s.ts > winEnd + stepSec) {
                ++sampleIdx;
                continue;
            }
            bin = qBound(0, static_cast<int>((s.ts - winStart) / stepSec), kBins - 1);
        } else {
            bin = qBound(0, kBins - 1 - (sampleIdx * kBins) / qMax(1, filteredCount), kBins - 1);
        }
        if (s.blocked) ++blkBins[bin];
        else ++okBins[bin];
        rxBins[bin] += s.rx;
        txBins[bin] += s.tx;
        ++sampleIdx;
    }

    if (liveBwBins) {
        for (auto it = liveBwBins->cbegin(); it != liveBwBins->cend(); ++it) {
            const qint64 bt = it.key();
            if (bt < winStart || bt >= winEnd) continue;
            const int bin = qBound(0, static_cast<int>((bt - winStart) / stepSec), kBins - 1);
            rxBins[bin] += it.value().first;
            txBins[bin] += it.value().second;
        }
    }

    QVariantList out;
    out.reserve(kBins);
    for (int i = 0; i < kBins; ++i) {
        const qint64 binTs = winStart + static_cast<qint64>(i) * stepSec;
        out.append(QVariantMap{
            {QStringLiteral("allowed"), okBins[i]},
            {QStringLiteral("blocked"), blkBins[i]},
            {QStringLiteral("total"), okBins[i] + blkBins[i]},
            {QStringLiteral("rxBytes"), rxBins[i]},
            {QStringLiteral("txBytes"), txBins[i]},
            {QStringLiteral("dataBytes"), rxBins[i] + txBins[i]},
            {QStringLiteral("ts"), binTs},
            {QStringLiteral("timeLabel"), QDateTime::fromSecsSinceEpoch(binTs).toString(tsFmt)},
        });
    }
    return out;
}
} // namespace

ConnectionListModel::ConnectionListModel(const std::deque<ConnRecord>* source, QObject* parent)
    : QAbstractListModel(parent), m_source(source) {}

int ConnectionListModel::rowCount(const QModelIndex& parent) const {
    if (parent.isValid()) return 0;
    return m_filtered.size();
}

QVariant ConnectionListModel::data(const QModelIndex& index, int role) const {
    if (!index.isValid() || !m_source || index.row() < 0 || index.row() >= m_filtered.size()) {
        return QVariant();
    }
    const int srcIdx = m_filtered.at(index.row());
    if (srcIdx < 0 || static_cast<size_t>(srcIdx) >= m_source->size()) return QVariant();
    const ConnRecord& c = (*m_source)[static_cast<size_t>(srcIdx)];
    switch (role) {
        case ConnIdRole: return c.id;
        case ProfileKeyRole: return c.profileKey;
        case TargetRole: return c.domain.isEmpty() ? c.ip : c.domain;
        case DomainRole: return c.domain;
        case IpRole: return c.ip;
        case PortRole: return c.port;
        case ProtoRole: return c.proto;
        case CountryRole: return c.country;
        case AppRole: return c.profileName;
        case ScopeRole: return c.scope;
        case DirectionRole: return c.direction;
        case VerdictRole: return c.verdict;
        case TunneledRole: return c.tunneled;
        case ReasonRole: return c.reason;
        case AsOwnerRole: return c.asOwner;
        case BytesRole: return c.bytesStr;
        case ActiveRole: return c.active;
        case InternalRole: return c.internal;
        case ConnTypeRole: return c.connType;
        case TimeRole: return formatConnTime(c.startedTs);
        case FullTimeRole: return formatConnFullTime(c.startedTs);
        case EndedTimeRole: return c.endedTs > 0 ? formatConnFullTime(c.endedTs) : QString();
        case DurationRole: {
            if (c.startedTs <= 0) return QStringLiteral("—");
            const qint64 end = c.endedTs > 0 ? c.endedTs : QDateTime::currentSecsSinceEpoch();
            const qint64 sec = qMax<qint64>(0, end - c.startedTs);
            if (sec < 60) return QStringLiteral("%1s").arg(sec);
            if (sec < 3600) return QStringLiteral("%1m %2s").arg(sec / 60).arg(sec % 60);
            return QStringLiteral("%1h %2m").arg(sec / 3600).arg((sec % 3600) / 60);
        }
        case RxStrRole: return c.rxStr.isEmpty() ? formatBytesStatic(c.rx) : c.rxStr;
        case TxStrRole: return c.txStr.isEmpty() ? formatBytesStatic(c.tx) : c.txStr;
        case AsnRole: return c.asn;
        case LocalIpRole: return c.localIp;
        case LocalPortRole: return c.localPort;
        case IpVersionRole: return c.ipVersion;
        case PidRole: return c.pid;
        case ProcessPathRole: return c.processPath;
        case ReasonOptionKeyRole: return c.reasonOptionKey;
        case FilterListsRole: return c.filterLists;
        case EncryptedRole: return c.encrypted;
        default: return QVariant();
    }
}

QHash<int, QByteArray> ConnectionListModel::roleNames() const {
    static const QHash<int, QByteArray> roles{
        {ConnIdRole, "connId"},
        {ProfileKeyRole, "profileKey"},
        {TargetRole, "target"},
        {DomainRole, "domain"},
        {IpRole, "ip"},
        {PortRole, "port"},
        {ProtoRole, "proto"},
        {CountryRole, "country"},
        {AppRole, "app"},
        {ScopeRole, "scope"},
        {DirectionRole, "direction"},
        {VerdictRole, "verdict"},
        {TunneledRole, "tunneled"},
        {ReasonRole, "reason"},
        {AsOwnerRole, "asOwner"},
        {BytesRole, "bytes"},
        {ActiveRole, "active"},
        {InternalRole, "internal"},
        {ConnTypeRole, "connType"},
        {TimeRole, "timeStr"},
        {FullTimeRole, "fullTimeStr"},
        {EndedTimeRole, "endedTimeStr"},
        {DurationRole, "durationStr"},
        {RxStrRole, "rxStr"},
        {TxStrRole, "txStr"},
        {AsnRole, "asn"},
        {LocalIpRole, "localIp"},
        {LocalPortRole, "localPort"},
        {IpVersionRole, "ipVersion"},
        {PidRole, "pid"},
        {ProcessPathRole, "processPath"},
        {ReasonOptionKeyRole, "reasonOptionKey"},
        {FilterListsRole, "filterLists"},
        {EncryptedRole, "encrypted"},
    };
    return roles;
}

void ConnectionListModel::setSearchQuery(const QString& q) {
    if (m_searchQuery == q) return;
    m_searchQuery = q;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setScopeInternet(bool v) {
    if (m_scopeInternet == v) return;
    m_scopeInternet = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setScopeLan(bool v) {
    if (m_scopeLan == v) return;
    m_scopeLan = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setScopeLocal(bool v) {
    if (m_scopeLocal == v) return;
    m_scopeLocal = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setDirFilter(const QString& v) {
    if (m_dirFilter == v) return;
    m_dirFilter = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setVerdictFilter(const QString& v) {
    if (m_verdictFilter == v) return;
    m_verdictFilter = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setHideDnsNoise(bool v) {
    if (m_hideDnsNoise == v) return;
    m_hideDnsNoise = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setHideLocalhost(bool v) {
    if (m_hideLocalhost == v) return;
    m_hideLocalhost = v;
    emit filterChanged();
    refilter(false);
}

void ConnectionListModel::setPage(int page) {
    const int clamped = qBound(1, page, qMax(1, m_totalPages));
    if (m_page == clamped) return;
    m_page = clamped;
    emit paginationChanged();
    refilter(false);
}

void ConnectionListModel::setPageSize(int pageSize) {
    const int normalized = pageSize <= 0 ? 0 : qBound(10, pageSize, 500);
    if (m_pageSize == normalized) return;
    m_pageSize = normalized;
    m_page = 1;
    emit paginationChanged();
    refilter(false);
}

void ConnectionListModel::syncFrom(int limit) {
    m_limit = limit;
    refilter(true);
}

void ConnectionListModel::refilter(bool preserveOnSameShape) {
    if (!m_source) return;
    const QString q = m_searchQuery.trimmed().toLower();
    const bool anyScope = m_scopeInternet || m_scopeLan || m_scopeLocal;
    const int cap = qMin(m_limit, static_cast<int>(m_source->size()));

    QVector<int> allFiltered;
    allFiltered.reserve(cap);
    for (int i = 0; i < cap; ++i) {
        const ConnRecord& c = (*m_source)[static_cast<size_t>(i)];
        if (!q.isEmpty()) {
            const QString target = c.domain.isEmpty() ? c.ip : c.domain;
            const QString portStr = c.port > 0 ? QString::number(c.port) : QString();
            const bool isDigits = std::all_of(q.cbegin() + 1, q.cend(), [](QChar ch) { return ch.isDigit(); });
            if (q.startsWith(QLatin1String("port:"))) {
                const QString needle = q.mid(5).trimmed();
                if (portStr.isEmpty() || (!needle.isEmpty() && portStr != needle)) {
                    continue;
                }
            } else if (q.startsWith(QLatin1Char(':')) && q.size() > 1 && isDigits) {
                if (portStr != q.mid(1)) {
                    continue;
                }
            } else {
                const QString hostPort = portStr.isEmpty() ? QString() : (target + QLatin1Char(':') + portStr);
                const QString protoPort = portStr.isEmpty() ? QString() : (c.proto + QLatin1Char('/') + portStr);
                const bool portMatch = !portStr.isEmpty() && (portStr == q || portStr.contains(q));
                if (!target.contains(q, Qt::CaseInsensitive) &&
                    !c.ip.contains(q, Qt::CaseInsensitive) &&
                    !c.profileName.contains(q, Qt::CaseInsensitive) &&
                    !c.country.contains(q, Qt::CaseInsensitive) &&
                    !c.asOwner.contains(q, Qt::CaseInsensitive) &&
                    !c.proto.contains(q, Qt::CaseInsensitive) &&
                    !hostPort.contains(q, Qt::CaseInsensitive) &&
                    !protoPort.contains(q, Qt::CaseInsensitive) &&
                    !portMatch) {
                    continue;
                }
            }
        }
        if (m_dirFilter != QLatin1String("all") && c.direction != m_dirFilter) continue;
        if (anyScope) {
            const bool hit = (m_scopeInternet && c.scope.contains(QLatin1String("internet")))
                          || (m_scopeLan && c.scope.contains(QLatin1String("lan")))
                          || (m_scopeLocal && c.scope.contains(QLatin1String("local")));
            if (!hit) continue;
        }
        if (m_verdictFilter != QLatin1String("all")) {
            const bool isBlk = (c.verdict == QLatin1String("block") || c.verdict == QLatin1String("drop") || c.verdict == QLatin1String("failed"));
            if (m_verdictFilter == QLatin1String("block") && !isBlk) continue;
            if (m_verdictFilter == QLatin1String("xray") && !c.tunneled) continue;
            if (m_verdictFilter == QLatin1String("permit") && isBlk) continue;
        }
        if (m_hideDnsNoise && isDnsNoiseConn(c)) continue;
        if (m_hideLocalhost && !m_scopeLocal && isLocalhostConn(c)) continue;
        allFiltered.append(i);
    }

    const int newTotal = allFiltered.size();
    const int newTotalPages = (m_pageSize <= 0) ? 1 : qMax(1, (newTotal + m_pageSize - 1) / m_pageSize);
    const int newPage = qBound(1, m_page, newTotalPages);
    const bool pagChanged = (newTotal != m_totalFilteredCount) || (newTotalPages != m_totalPages) || (newPage != m_page);
    m_totalFilteredCount = newTotal;
    m_totalPages = newTotalPages;
    m_page = newPage;

    QVector<int> next;
    if (m_pageSize <= 0) {
        next = std::move(allFiltered);
    } else {
        const int start = (m_page - 1) * m_pageSize;
        const int end = qMin(newTotal, start + m_pageSize);
        if (start < end) {
            next.reserve(end - start);
            for (int idx = start; idx < end; ++idx) {
                next.append(allFiltered.at(idx));
            }
        }
    }

    if (preserveOnSameShape && next.size() == m_filtered.size() && next == m_filtered) {
        if (!m_filtered.isEmpty()) {
            emit dataChanged(index(0), index(m_filtered.size() - 1));
        }
        if (pagChanged) emit paginationChanged();
        return;
    }

    const bool countChangedFlag = (next.size() != m_filtered.size());
    beginResetModel();
    m_filtered = std::move(next);
    endResetModel();
    if (countChangedFlag) emit countChanged();
    if (pagChanged) emit paginationChanged();
}

PortmasterIconProvider::PortmasterIconProvider(QSharedPointer<PortmasterIconStore> store)
    : QQuickImageProvider(QQuickImageProvider::Image), m_store(std::move(store)) {}

QImage PortmasterIconProvider::requestImage(const QString& id, QSize* size, const QSize& requestedSize) {
    const QString key = QUrl::fromPercentEncoding(id.section('?', 0, 0).toUtf8());
    QImage img;
    {
        QMutexLocker lock(&m_store->mutex);
        img = m_store->images.value(key);
    }
    if (img.isNull()) {
        static const QImage kEmptyPx = []() {
            QImage px(1, 1, QImage::Format_ARGB32_Premultiplied);
            px.fill(Qt::transparent);
            return px;
        }();
        if (size) *size = kEmptyPx.size();
        return kEmptyPx;
    }
    if (requestedSize.width() > 0 && requestedSize.height() > 0) {
        img = img.scaled(requestedSize, Qt::KeepAspectRatio, Qt::SmoothTransformation);
    }
    if (size) *size = img.size();
    return img;
}

PortmasterBackend::PortmasterBackend(bool startBackground, bool withTray, bool demoMode, QObject* parent)
    : QObject(parent),
      m_demoMode(demoMode),
      m_uiWindowVisible(!startBackground || demoMode),
      m_api(new PortApiClient(this)),
      m_appsTimer(new QTimer(this)),
      m_appsTickTimer(new QTimer(this)),
      m_settingsTimer(new QTimer(this)),
      m_connsTimer(new QTimer(this)),
      m_chartTickTimer(new QTimer(this)),
      m_zapretTuneTimer(new QTimer(this)),
      m_connModel(new ConnectionListModel(&m_connections, this)),
      m_activeAppsModel(new AppListModel(this)),
      m_mainAppsModel(new AppListModel(this)),
      m_withTray(withTray),
      m_iconStore(QSharedPointer<PortmasterIconStore>::create()),
      m_iconBatchTimer(new QTimer(this)),
      m_iconNotifyTimer(new QTimer(this)) {
    if (m_demoMode) {
        m_ru = false;
        m_settingsExpertise = 2;
        m_hwAccel = true;
        m_onlyNowApps = false;
        m_dashboardChartInternetOnly = true;
        m_dashboardMapActiveOnly = true;
        m_chartDataMode = false;
        m_xrayPingMode = QStringLiteral("tcp");
        m_historyLimit = 50000;
        m_themeMap = buildThemeMap(m_themeId, &m_themeId);
    } else {
        QSettings qs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
        m_ru = qs.value(QStringLiteral("lang"), QStringLiteral("ru")).toString() == QLatin1String("ru");
        m_settingsExpertise = qBound(0, qs.value(QStringLiteral("settingsExpertise"), 1).toInt(), 2);
        m_hwAccel = qs.value(QStringLiteral("hwAccel"), true).toBool();
        m_onlyNowApps = qs.value(QStringLiteral("onlyNowApps"), false).toBool();
        m_dashboardChartInternetOnly = qs.value(QStringLiteral("dashboardChartInternetOnly"), true).toBool();
        m_dashboardMapActiveOnly = qs.value(QStringLiteral("dashboardMapActiveOnly"), true).toBool();
        m_chartDataMode = qs.value(QStringLiteral("chartDataMode"), false).toBool();
        const QString savedPing = qs.value(QStringLiteral("xrayPingMode"), QStringLiteral("tcp")).toString().trimmed().toLower();
        m_xrayPingMode = (savedPing == QLatin1String("icmp") || savedPing == QLatin1String("http")) ? savedPing : QStringLiteral("tcp");
        m_historyLimit = qBound(500, qs.value(QStringLiteral("historyLimit"), 2000).toInt(), 50000);
        m_quickSetupDone = qs.value(QStringLiteral("quickSetupDone"), false).toBool();
        if (!m_quickSetupDone) {
            // Migrate flag written to the wrong QSettings namespace in earlier builds.
            const bool legacyDone = QSettings(QStringLiteral("Safing"), QStringLiteral("PortmasterQt"))
                .value(QStringLiteral("quickSetupDone"), false).toBool();
            if (legacyDone) {
                m_quickSetupDone = true;
                qs.setValue(QStringLiteral("quickSetupDone"), true);
                qs.sync();
            }
        }
        m_themeId = qs.value(QStringLiteral("themeId"), QStringLiteral("default-dark")).toString();
        m_themeMap = buildThemeMap(m_themeId, &m_themeId);
        m_hideGraphs = qs.value(QStringLiteral("hideGraphs"), false).toBool();
        m_entriesPerPage = qs.value(QStringLiteral("entriesPerPage"), 50).toInt();
        m_sidebarWidth = qBound(250, qs.value(QStringLiteral("sidebarWidth"), 320).toInt(), 560);
        m_sideDashOpen = qs.value(QStringLiteral("sideDashOpen"), false).toBool();
    }
    m_connModel->setPageSize(m_entriesPerPage);
    loadI18nCatalog();
    if (!m_demoMode) buildDesktopIconIndex();

    m_iconBatchTimer->setInterval(20);
    connect(m_iconBatchTimer, &QTimer::timeout, this, &PortmasterBackend::processNextIconBatch);

    m_iconNotifyTimer->setSingleShot(true);
    m_iconNotifyTimer->setInterval(300);
    connect(m_iconNotifyTimer, &QTimer::timeout, this, [this]() {
        ++m_iconVersion;
        emit iconsChanged();
        if (m_iconQueue.isEmpty() && m_iconPending.isEmpty()) {
            scheduleAppsRebuild();
        }
    });

    m_appsTimer->setSingleShot(true);
    m_appsTimer->setInterval(60);
    connect(m_appsTimer, &QTimer::timeout, this, [this]() {
        rebuildAppsCache();
        if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
    });

    m_appsTickTimer->setSingleShot(true);
    m_appsTickTimer->setInterval(5000);
    connect(m_appsTickTimer, &QTimer::timeout, this, [this]() {
        rebuildAppsCache();
        if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
    });

    m_settingsTimer->setSingleShot(true);
    m_settingsTimer->setInterval(80);
    connect(m_settingsTimer, &QTimer::timeout, this, [this]() {
        rebuildSettingsCache();
        if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
    });

    m_connsTimer->setSingleShot(true);
    m_connsTimer->setInterval(650);
    connect(m_connsTimer, &QTimer::timeout, this, [this]() {
        rebuildConnectionsCache();
        scheduleAppsTickRebuild();
    });

    m_chartTickTimer->setInterval(10000);
    connect(m_chartTickTimer, &QTimer::timeout, this, [this]() {
        rebuildChartBinsOnly();
    });

    m_zapretTuneTimer->setInterval(1000);
    connect(m_zapretTuneTimer, &QTimer::timeout, this, &PortmasterBackend::pollZapretAutotune);

    if (m_withTray) setupTray();
    if (m_demoMode) {
        loadDemoData();
        return;
    }
    m_chartTickTimer->start();
    connect(m_api, &PortApiClient::connectionChanged, this, &PortmasterBackend::onConnectionChanged);
    m_api->start();

    auto* poll = new QTimer(this);
    poll->setInterval(5000);
    connect(poll, &QTimer::timeout, this, &PortmasterBackend::refreshHttpData);
    poll->start();
}

PortmasterBackend::~PortmasterBackend() {
    if (m_iconBatchTimer) m_iconBatchTimer->stop();
    if (m_iconNotifyTimer) m_iconNotifyTimer->stop();
    if (m_appsTimer) m_appsTimer->stop();
    if (m_appsTickTimer) m_appsTickTimer->stop();
    if (m_settingsTimer) m_settingsTimer->stop();
    if (m_connsTimer) m_connsTimer->stop();
    if (m_chartTickTimer) m_chartTickTimer->stop();
    if (m_zapretTuneTimer) m_zapretTuneTimer->stop();
}

QQuickImageProvider* PortmasterBackend::createIconProvider() const {
    return new PortmasterIconProvider(m_iconStore);
}

void PortmasterBackend::loadI18nCatalog() {
    QFile f(QStringLiteral(":/qt/qml/Portmaster/cfg_i18n.json"));
    if (!f.open(QIODevice::ReadOnly)) return;
    const QJsonObject root = QJsonDocument::fromJson(f.readAll()).object();
    const QJsonObject ru = root.value(QStringLiteral("ru")).toObject();
    const QJsonObject en = root.value(QStringLiteral("en")).toObject();
    for (auto it = ru.constBegin(); it != ru.constEnd(); ++it) {
        m_i18nRu.insert(it.key(), it.value().toString());
    }
    for (auto it = en.constBegin(); it != en.constEnd(); ++it) {
        m_i18nEn.insert(it.key(), it.value().toString());
    }
}

void PortmasterBackend::buildDesktopIconIndex() {
    QStringList dirs = QStandardPaths::standardLocations(QStandardPaths::ApplicationsLocation);
    const QString flatpakSys = QStringLiteral("/var/lib/flatpak/exports/share/applications");
    if (QDir(flatpakSys).exists() && !dirs.contains(flatpakSys)) dirs.append(flatpakSys);

    for (const QString& dir : dirs) {
        QDirIterator it(dir, QStringList{QStringLiteral("*.desktop")}, QDir::Files, QDirIterator::Subdirectories);
        while (it.hasNext()) {
            QFile f(it.next());
            if (!f.open(QIODevice::ReadOnly | QIODevice::Text)) continue;
            QString execLine, iconName, dispName, wmClass;
            bool inEntry = false;
            QTextStream in(&f);
            while (!in.atEnd()) {
                const QString line = in.readLine().trimmed();
                if (line.isEmpty() || line.startsWith('#')) continue;
                if (line.startsWith('[')) {
                    inEntry = (line == QLatin1String("[Desktop Entry]"));
                    continue;
                }
                if (!inEntry) continue;
                if (line.startsWith(QLatin1String("Exec="))) execLine = line.mid(5).trimmed();
                else if (line.startsWith(QLatin1String("Icon="))) iconName = line.mid(5).trimmed();
                else if (line.startsWith(QLatin1String("Name="))) dispName = line.mid(5).trimmed();
                else if (line.startsWith(QLatin1String("StartupWMClass="))) wmClass = line.mid(15).trimmed();
            }
            if (iconName.isEmpty()) continue;

            auto putIfEmpty = [&](const QString& k, const QString& v) {
                if (!k.isEmpty() && !m_desktopIcons.contains(k)) m_desktopIcons.insert(k, v);
            };
            if (!execLine.isEmpty()) {
                QString tok;
                const QStringList parts = execLine.split(QRegularExpression(QStringLiteral("\\s+")), Qt::SkipEmptyParts);
                for (const QString& raw : parts) {
                    QString p = raw;
                    p.remove('"').remove('\'');
                    if (p.isEmpty() || p.contains('=')) continue;
                    const QString base = QFileInfo(p).fileName().toLower();
                    if (base == QLatin1String("env") || base == QLatin1String("sh") || base == QLatin1String("bash") || base == QLatin1String("gtk-launch")) continue;
                    tok = base;
                    break;
                }
                if (!tok.isEmpty()) m_desktopIcons.insert(tok, iconName);
            }
            putIfEmpty(wmClass.toLower(), iconName);
            putIfEmpty(dispName.toLower(), iconName);
            putIfEmpty(QFileInfo(it.filePath()).completeBaseName().toLower(), iconName);
        }
    }
}

bool PortmasterBackend::hasCachedIcon(const QString& profileKey) const {
    QMutexLocker lock(&m_iconStore->mutex);
    return !m_iconStore->images.value(profileKey).isNull();
}

void PortmasterBackend::queueIconResolve(const QString& profileKey, bool prioritize) {
    if (m_iconAttempted.contains(profileKey) || m_iconQueued.contains(profileKey)) return;
    m_iconQueued.insert(profileKey);
    if (prioritize) m_iconQueue.prepend(profileKey);
    else m_iconQueue.append(profileKey);
    if (m_iconBatchTimer && !m_iconBatchTimer->isActive()) {
        m_iconBatchTimer->start();
    }
}

void PortmasterBackend::processNextIconBatch() {
    if (m_iconQueue.isEmpty()) {
        if (m_iconBatchTimer) m_iconBatchTimer->stop();
        return;
    }
    int resolvedAny = 0;
    const int batchLimit = 10;
    for (int processed = 0; processed < batchLimit && !m_iconQueue.isEmpty(); ++processed) {
        const QString profileKey = m_iconQueue.takeFirst();
        m_iconQueued.remove(profileKey);
        if (m_iconAttempted.contains(profileKey) || !m_profiles.contains(profileKey)) continue;
        m_iconAttempted.insert(profileKey);

        const QJsonObject profile = m_profiles.value(profileKey);
        QString path = profile.value(QStringLiteral("PresentationPath")).toString();
        if (path.isEmpty()) path = profile.value(QStringLiteral("LinkedPath")).toString();
        const QString name = profile.value(QStringLiteral("Name")).toString(profile.value(QStringLiteral("ID")).toString());

        const QFileInfo fi(path);
        QString base = fi.fileName().toLower();
        if (base.endsWith(QLatin1String(".exe"))) base.chop(4);
        QString baseNoBin = base;
        if (baseNoBin.endsWith(QLatin1String("-bin"))) baseNoBin.chop(4);

        QStringList candidates;
        auto addCand = [&](const QString& s) {
            if (!s.isEmpty() && !candidates.contains(s)) candidates.append(s);
        };
        addCand(m_desktopIcons.value(base));
        addCand(m_desktopIcons.value(baseNoBin));
        addCand(m_desktopIcons.value(name.toLower()));
        addCand(base);
        addCand(baseNoBin);
        addCand(name.toLower());

        QIcon resolved;
        for (const QString& cand : candidates) {
            if (QFileInfo::exists(cand) && QFileInfo(cand).isFile()) {
                QIcon fileIcon(cand);
                if (!fileIcon.isNull()) { resolved = fileIcon; break; }
            }
            if (QIcon::hasThemeIcon(cand)) {
                resolved = QIcon::fromTheme(cand);
                if (!resolved.isNull()) break;
            }
        }

        if (!resolved.isNull()) {
            const QImage img = resolved.pixmap(48, 48).toImage();
            if (!img.isNull()) {
                {
                    QMutexLocker lock(&m_iconStore->mutex);
                    m_iconStore->images.insert(profileKey, img);
                }
                ++resolvedAny;
                continue;
            }
        }

        const QJsonArray icons = profile.value(QStringLiteral("Icons")).toArray();
        if (!icons.isEmpty() && m_iconPending.size() < 4) {
            const QJsonObject first = icons.first().toObject();
            if (first.value(QStringLiteral("Type")).toString() == QLatin1String("api")) {
                const QString val = first.value(QStringLiteral("Value")).toString();
                if (!val.isEmpty() && !m_iconPending.contains(profileKey)) {
                    m_iconPending.insert(profileKey);
                    QPointer<PortmasterBackend> self(this);
                    m_api->httpGet(QStringLiteral("/api/v1/profile/icon/") + QString::fromUtf8(QUrl::toPercentEncoding(val)),
                        [self, profileKey](int code, const QByteArray& body, const QString&) {
                            if (!self) return;
                            self->m_iconPending.remove(profileKey);
                            if (code != 200 || body.isEmpty()) return;
                            QImage img = QImage::fromData(body);
                            if (img.isNull()) return;
                            {
                                QMutexLocker lock(&self->m_iconStore->mutex);
                                self->m_iconStore->images.insert(profileKey, img.scaled(64, 64, Qt::KeepAspectRatio, Qt::SmoothTransformation));
                            }
                            if (self->m_iconNotifyTimer) self->m_iconNotifyTimer->start();
                        });
                }
            }
        }
    }
    if (resolvedAny > 0 || (m_iconQueue.isEmpty() && m_iconPending.isEmpty())) {
        if (m_iconNotifyTimer) m_iconNotifyTimer->start();
    }
}

QString PortmasterBackend::cfgText(const QString& key, const QString& lang) const {
    const bool useRu = lang.isEmpty() ? m_ru : (lang == QLatin1String("ru"));
    const auto& dict = useRu ? m_i18nRu : m_i18nEn;
    if (dict.contains(key)) return dict.value(key);
    return key;
}
QString PortmasterBackend::formatBytes(qint64 bytes) const {
    return formatBytesStatic(bytes);
}

QJsonValue PortmasterBackend::effectiveValue(const QString& key) const {
    return effectiveCfgVal(m_settings.value(key));
}

bool PortmasterBackend::globalVpn() const {
    return effectiveValue(QStringLiteral("spn/use")).toBool(false);
}

bool PortmasterBackend::globalSplit() const {
    return effectiveValue(QStringLiteral("splittun/use")).toBool(false);
}

bool PortmasterBackend::autoConnectXray() const {
    return effectiveValue(QStringLiteral("xray/autoConnect")).toBool(false);
}

bool PortmasterBackend::xrayAutoUpdate() const {
    return effectiveValue(QStringLiteral("xray/autoUpdate")).toBool(false);
}

QString PortmasterBackend::xrayGeodataSource() const {
    const QString src = effectiveValue(QStringLiteral("xray/geodataSource")).toString(QStringLiteral("loyalsoldier")).trimmed().toLower();
    return src.isEmpty() ? QStringLiteral("loyalsoldier") : src;
}

QString PortmasterBackend::xrayGeoipUrl() const {
    return effectiveValue(QStringLiteral("xray/geoipUrl")).toString().trimmed();
}

QString PortmasterBackend::xrayGeositeUrl() const {
    return effectiveValue(QStringLiteral("xray/geositeUrl")).toString().trimmed();
}

bool PortmasterBackend::zapretAutoUpdate() const {
    return effectiveValue(QStringLiteral("zapret/autoUpdate")).toBool(true);
}

bool PortmasterBackend::zapretAutoStart() const {
    return effectiveValue(QStringLiteral("zapret/autoStart")).toBool(false);
}

bool PortmasterBackend::zapretGameFilter() const {
    return effectiveValue(QStringLiteral("zapret/gameFilter")).toBool(false);
}

bool PortmasterBackend::zapretSmartScope() const {
    return effectiveValue(QStringLiteral("zapret/smartScope")).toBool(true);
}

void PortmasterBackend::setSettingsExpertise(int level) {
    const int clamped = qBound(0, level, 2);
    if (m_settingsExpertise == clamped) return;
    m_settingsExpertise = clamped;
    if (!m_demoMode) {
        QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("settingsExpertise"), clamped);
    }
    emit settingsExpertiseChanged();
}

bool PortmasterBackend::historyEnabled() const {
    return effectiveValue(QStringLiteral("history/enable")).toBool(true);
}

bool PortmasterBackend::blockInternet() const {
    return jsonToBool(effectiveValue(QStringLiteral("filter/blockInternet")));
}

bool PortmasterBackend::blockLan() const {
    return jsonToBool(effectiveValue(QStringLiteral("filter/blockLAN")));
}

bool PortmasterBackend::blockP2p() const {
    return jsonToBool(effectiveValue(QStringLiteral("filter/blockP2P")));
}

bool PortmasterBackend::blockInbound() const {
    return jsonToBool(effectiveValue(QStringLiteral("filter/blockInbound")), true);
}

bool PortmasterBackend::preventDnsBypass() const {
    return jsonToBool(effectiveValue(QStringLiteral("filter/preventBypassing")), true);
}

bool PortmasterBackend::dnsNoInsecure() const {
    return jsonToBool(effectiveValue(QStringLiteral("dns/noInsecureProtocols")));
}

bool PortmasterBackend::dnsIgnoreSystem() const {
    return jsonToBool(effectiveValue(QStringLiteral("dns/noAssignedNameservers")));
}

bool PortmasterBackend::dnsUseStaleCache() const {
    return jsonToBool(effectiveValue(QStringLiteral("dns/useStaleCache")));
}

QStringList PortmasterBackend::dnsServers() const {
    QStringList out;
    for (const auto& v : effectiveValue(QStringLiteral("dns/nameservers")).toArray()) {
        const QString s = v.toString().trimmed();
        if (!s.isEmpty()) out << s;
    }
    return out;
}

QString PortmasterBackend::dnsSummary() const {
    return summarizeDnsList(dnsServers(), m_ru);
}

void PortmasterBackend::setLanguage(const QString& code) {
    bool next = (code == QLatin1String("ru"));
    if (m_ru == next) return;
    m_ru = next;
    if (!m_demoMode) {
        QSettings qs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
        qs.setValue(QStringLiteral("lang"), code);
    }
    emit langChanged();
    rebuildAppsCache();
    rebuildSettingsCache();
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
}

QString PortmasterBackend::t(const QString& key, const QString& lang) const {
    static const QMap<QString, QString> ru = {
        {"nav.apps", "Приложения"}, {"nav.monitor", "Монитор активности"},
        {"nav.xray", "Xray VPN"}, {"nav.zapret", "Anti-DPI"}, {"nav.settings", "Настройки"},
        {"nav.help", "Справка"}, {"nav.tools", "Инструменты"},
        {"nav.pause", "Пауза"}, {"nav.power", "Питание"},
        {"apps.title", "Приложения"}, {"apps.search", "Поиск приложений..."},
        {"apps.active", "Активные"}, {"apps.all", "Все приложения"},
        {"apps.globalRouting", "Глобальная маршрутизация:"},
        {"apps.selective", "Выборочно"}, {"apps.allVpn", "Всё через Xray"},
        {"apps.resetDirect", "Сбросить переопределения"},
        {"apps.newProfile", "+ Создать профиль"}, {"apps.import", "Импорт JSON"},
        {"apps.filterAll", "Все"}, {"apps.filterActive", "Активные"},
        {"apps.filterOffline", "Неактивные"}, {"apps.filterVpn", "Xray"},
        {"apps.filterBlocked", "Блок."},
        {"app.back", "← Приложения"}, {"app.permit", "Разрешить"},
        {"app.ask", "Запрос"}, {"app.block", "Блокировать"},
        {"app.connections", "Соединения"}, {"app.rules", "Правила и сеть"},
        {"app.settings", "Настройки профиля"}, {"app.details", "Детали и тест пути"},
        {"app.promote", "В глобальные"}, {"app.export", "Экспорт JSON"},
        {"app.delete", "Удалить профиль"},
        {"mon.title", "Сетевая активность"}, {"mon.clear", "Очистить историю"},
        {"mon.all", "Все"}, {"mon.internet", "Интернет"}, {"mon.lan", "LAN"},
        {"mon.local", "Локальные"}, {"mon.inbound", "Входящие"},
        {"mon.permitted", "Разрешённые"}, {"mon.blocked", "Блокированные"},
        {"xray.title", "Xray VPN Шлюз и Маршрутизация"},
        {"xray.connect", "Подключить"}, {"xray.disconnect", "Отключить"},
        {"xray.dlBin", "Скачать xray-rust"}, {"xray.dlGeo", "Скачать GeoIP & GeoSite"},
        {"xray.addSub", "Добавить подписку"}, {"xray.addManual", "Добавить ссылку"},
        {"xray.defaultVpn", "Весь трафик через Xray по умолчанию"},
        {"xray.autoConnect", "Автоподключение Xray при запуске"},
        {"set.title", "Глобальные настройки"}, {"set.search", "Поиск настройки..."},
        {"set.uiTitle", "Интерфейс, ОЗУ и безопасность веб-порта :817"},
        {"set.keepPort", "Держать веб-порт :817 открытым постоянно"},
        {"set.portOpen", "Порт открыт"},
        {"set.portClosed", "Порт закрыт — работает только локальный Unix-сокет"},
        {"set.export", "Экспорт"}, {"set.import", "Импорт"},
        {"set.appendDns", "Добавлять в конец (не заменять текущие)"},
        {"dash.protected", "Защита активна"}, {"dash.paused", "На паузе"},
        {"dash.offline", "Нет связи с ядром"},
        {"dash.offlineHint", "Сервис portmaster запущен? Фоновое ядро необходимо для работы защиты и настроек."},
        {"dash.prompts", "Ожидающие запросы"}, {"dash.alerts", "Уведомления"},
        {"dash.allowAll", "Разрешить все"}, {"dash.blockAll", "Блокировать все"},
    };
    static const QMap<QString, QString> en = {
        {"nav.apps", "Apps"}, {"nav.monitor", "Monitor"},
        {"nav.xray", "Xray VPN"}, {"nav.zapret", "Anti-DPI"}, {"nav.settings", "Settings"},
        {"nav.help", "Support"}, {"nav.tools", "Tools"},
        {"nav.pause", "Pause"}, {"nav.power", "Power"},
        {"apps.title", "Applications"}, {"apps.search", "Search applications..."},
        {"apps.active", "Active"}, {"apps.all", "All Applications"},
        {"apps.globalRouting", "Global Routing:"},
        {"apps.selective", "Selective"}, {"apps.allVpn", "All via Xray"},
        {"apps.resetDirect", "Reset Overrides"},
        {"apps.newProfile", "+ New Profile"}, {"apps.import", "Import JSON"},
        {"apps.filterAll", "All"}, {"apps.filterActive", "Active"},
        {"apps.filterOffline", "Offline"}, {"apps.filterVpn", "Xray"},
        {"apps.filterBlocked", "Blocked"},
        {"app.back", "← Applications"}, {"app.permit", "Permit"},
        {"app.ask", "Ask"}, {"app.block", "Block"},
        {"app.connections", "Connections"}, {"app.rules", "Rules & Routing"},
        {"app.settings", "App Settings"}, {"app.details", "Details & Path Tester"},
        {"app.promote", "Promote Global"}, {"app.export", "Export JSON"},
        {"app.delete", "Delete Profile"},
        {"mon.title", "Network Activity"}, {"mon.clear", "Clear History"},
        {"mon.all", "All"}, {"mon.internet", "Internet"}, {"mon.lan", "LAN"},
        {"mon.local", "Local"}, {"mon.inbound", "Inbound"},
        {"mon.permitted", "Permitted"}, {"mon.blocked", "Blocked"},
        {"xray.title", "Xray VPN Gateway & Routing"},
        {"xray.connect", "Connect"}, {"xray.disconnect", "Disconnect"},
        {"xray.dlBin", "Download xray-rust"}, {"xray.dlGeo", "Download GeoIP & GeoSite"},
        {"xray.addSub", "Add Subscription"}, {"xray.addManual", "Add Direct Link"},
        {"xray.defaultVpn", "Route All Apps via Xray by Default"},
        {"xray.autoConnect", "Auto-Connect Xray on Startup"},
        {"set.title", "Global Settings"}, {"set.search", "Search settings..."},
        {"set.uiTitle", "User Interfaces, RAM Footprint & Port :817 Security"},
        {"set.keepPort", "Keep Web API Port :817 Continuously Open"},
        {"set.portOpen", "Listening"},
        {"set.portClosed", "Closed — Unix Socket IPC Active"},
        {"set.export", "Export"}, {"set.import", "Import"},
        {"set.appendDns", "Append to bottom (do not replace existing)"},
        {"dash.protected", "Protected"}, {"dash.paused", "Paused"},
        {"dash.offline", "Connecting to Core..."},
        {"dash.offlineHint", "Is the portmaster service running? The background core is required for protection and settings."},
        {"dash.prompts", "Connection Prompts"}, {"dash.alerts", "Live Alerts"},
        {"dash.allowAll", "Allow All"}, {"dash.blockAll", "Block All"},
    };
    const bool useRu = lang.isEmpty() ? m_ru : (lang == QLatin1String("ru"));
    const auto& dict = useRu ? ru : en;
    return dict.value(key, key);
}

QIcon PortmasterBackend::buildShieldIcon(const QColor& c) const {
    QPixmap pm(64, 64);
    pm.fill(Qt::transparent);
    QPainter p(&pm);
    p.setRenderHint(QPainter::Antialiasing);
    QPolygon poly;
    poly << QPoint(32, 6) << QPoint(54, 15) << QPoint(54, 33) << QPoint(32, 57) << QPoint(10, 33) << QPoint(10, 15);
    p.setBrush(c);
    p.setPen(QPen(Qt::white, 2));
    p.drawPolygon(poly);
    p.setPen(QPen(Qt::white, 4, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
    p.drawLine(22, 33, 29, 41);
    p.drawLine(29, 41, 43, 24);
    return QIcon(pm);
}

QIcon PortmasterBackend::loadTrayShieldIcon(const QString& colorName) const {
    bool useDarkGlyph = false;
    if (m_trayTheme == QLatin1String("light")) {
        useDarkGlyph = true;
    } else if (m_trayTheme == QLatin1String("dark")) {
        useDarkGlyph = false;
    } else {
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
        if (const auto* hints = QGuiApplication::styleHints()) {
            useDarkGlyph = (hints->colorScheme() == Qt::ColorScheme::Light);
        }
#endif
    }
    const QString variant = useDarkGlyph ? QStringLiteral("dark") : QStringLiteral("light");
    QIcon icon;
    const QString res64 = QStringLiteral(":/qt/qml/Portmaster/icons/pm_%1_%2_64.png").arg(variant, colorName);
    const QString res128 = QStringLiteral(":/qt/qml/Portmaster/icons/pm_%1_%2_128.png").arg(variant, colorName);
    if (QFile::exists(res64)) icon.addFile(res64, QSize(64, 64));
    if (QFile::exists(res128)) icon.addFile(res128, QSize(128, 128));
    if (!icon.isNull()) return icon;
    if (colorName == QLatin1String("blue")) return buildShieldIcon(QColor(0x4e, 0x97, 0xfa));
    if (colorName == QLatin1String("green")) return buildShieldIcon(QColor(0x1d, 0xe9, 0x66));
    if (colorName == QLatin1String("yellow")) return buildShieldIcon(QColor(0xe9, 0xd8, 0x1d));
    return buildShieldIcon(QColor(0xd1, 0x2e, 0x2e));
}

void PortmasterBackend::setupTray() {
    if (!QSystemTrayIcon::isSystemTrayAvailable()) return;
    QSettings uiPrefs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
    m_trayTheme = uiPrefs.value(QStringLiteral("trayIconTheme"), QStringLiteral("system")).toString();

    m_tray = new QSystemTrayIcon(loadTrayShieldIcon(QStringLiteral("red")), this);
    m_trayMenu = new QMenu();

    m_trayStatusAct = m_trayMenu->addAction(QStringLiteral("Status: unknown"));
    m_trayStatusAct->setEnabled(false);
    m_trayMenu->addSeparator();

    m_trayPauseInfoAct = m_trayMenu->addAction(QStringLiteral("Portmaster is paused"));
    m_trayPauseInfoAct->setEnabled(false);
    m_trayPauseInfoAct->setVisible(false);
    m_trayResumeAct = m_trayMenu->addAction(QStringLiteral("Resume now"));
    connect(m_trayResumeAct, &QAction::triggered, this, &PortmasterBackend::resumeProtection);
    m_trayResumeAct->setVisible(false);

    m_trayPauseSubmenu = m_trayMenu->addMenu(QStringLiteral("Pause"));
    m_trayPauseVpn5Act = m_trayPauseSubmenu->addAction(QStringLiteral("Pause Xray VPN for 5 minutes"));
    connect(m_trayPauseVpn5Act, &QAction::triggered, this, [this]() { pauseProtection(5, true); });
    m_trayPauseVpn15Act = m_trayPauseSubmenu->addAction(QStringLiteral("Pause Xray VPN for 15 minutes"));
    connect(m_trayPauseVpn15Act, &QAction::triggered, this, [this]() { pauseProtection(15, true); });
    m_trayPauseVpn60Act = m_trayPauseSubmenu->addAction(QStringLiteral("Pause Xray VPN for 1 hour"));
    connect(m_trayPauseVpn60Act, &QAction::triggered, this, [this]() { pauseProtection(60, true); });
    m_trayPauseSubmenu->addSeparator();
    connect(m_trayPauseSubmenu->addAction(QStringLiteral("Pause for 5 minutes")), &QAction::triggered, this, [this]() { pauseProtection(5, false); });
    connect(m_trayPauseSubmenu->addAction(QStringLiteral("Pause for 15 minutes")), &QAction::triggered, this, [this]() { pauseProtection(15, false); });
    connect(m_trayPauseSubmenu->addAction(QStringLiteral("Pause for 1 hour")), &QAction::triggered, this, [this]() { pauseProtection(60, false); });
    m_trayMenu->addSeparator();

    m_trayVpnStatusAct = m_trayMenu->addAction(QStringLiteral("Xray VPN: Disconnected"));
    m_trayVpnStatusAct->setEnabled(false);
    m_trayVpnToggleAct = m_trayMenu->addAction(QStringLiteral("Connect Xray VPN"));
    connect(m_trayVpnToggleAct, &QAction::triggered, this, &PortmasterBackend::toggleXrayConnect);
    m_trayVpnAllAppsAct = m_trayMenu->addAction(QStringLiteral("Route All Apps via Xray VPN"));
    m_trayVpnAllAppsAct->setCheckable(true);
    connect(m_trayVpnAllAppsAct, &QAction::triggered, this, &PortmasterBackend::toggleGlobalVpn);
    m_trayMenu->addSeparator();

    auto* themeMenu = m_trayMenu->addMenu(QStringLiteral("Icon Theme"));
    m_trayThemeSysAct = themeMenu->addAction(QStringLiteral("System"));
    m_trayThemeLightAct = themeMenu->addAction(QStringLiteral("Light"));
    m_trayThemeDarkAct = themeMenu->addAction(QStringLiteral("Dark"));
    for (auto* a : {m_trayThemeSysAct, m_trayThemeLightAct, m_trayThemeDarkAct}) a->setCheckable(true);
    auto setTheme = [this](const QString& th) {
        m_trayTheme = th;
        QSettings prefs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
        prefs.setValue(QStringLiteral("trayIconTheme"), th);
        updateTrayIcon();
    };
    connect(m_trayThemeSysAct, &QAction::triggered, this, [setTheme]() { setTheme(QStringLiteral("system")); });
    connect(m_trayThemeLightAct, &QAction::triggered, this, [setTheme]() { setTheme(QStringLiteral("light")); });
    connect(m_trayThemeDarkAct, &QAction::triggered, this, [setTheme]() { setTheme(QStringLiteral("dark")); });
    m_trayMenu->addSeparator();

    auto openWebUrl = [this](const QString& url) {
        m_api->httpPost(QStringLiteral("/api/v1/core/api-port"), "{\"lease\":\"open\"}", QStringLiteral("application/json"), nullptr);
        QDesktopServices::openUrl(QUrl(url));
    };
    m_trayOpenAngularAct = m_trayMenu->addAction(QStringLiteral("Open Angular UI"));
    connect(m_trayOpenAngularAct, &QAction::triggered, this, [openWebUrl]() {
        openWebUrl(QStringLiteral("http://127.0.0.1:817/ui/modules/portmaster/"));
    });
    m_trayOpenRustAct = m_trayMenu->addAction(QStringLiteral("Open Rust WASM UI"));
    connect(m_trayOpenRustAct, &QAction::triggered, this, [openWebUrl]() {
        openWebUrl(QStringLiteral("http://127.0.0.1:817/rust/"));
    });
    m_trayOpenQtAct = m_trayMenu->addAction(QStringLiteral("Open Qt 6 Native GUI"));
    connect(m_trayOpenQtAct, &QAction::triggered, this, &PortmasterBackend::showWindowRequested);
    m_trayOpenBrowserAct = m_trayMenu->addAction(QStringLiteral("Open in Web Browser"));
    connect(m_trayOpenBrowserAct, &QAction::triggered, this, [openWebUrl]() {
        openWebUrl(QStringLiteral("http://127.0.0.1:817"));
    });
    m_trayMenu->addSeparator();

    auto* quitAct = m_trayMenu->addAction(QStringLiteral("Exit UI"));
    connect(quitAct, &QAction::triggered, qApp, &QApplication::quit);
    auto* shutAct = m_trayMenu->addAction(QStringLiteral("Shut Down Portmaster"));
    connect(shutAct, &QAction::triggered, this, &PortmasterBackend::shutdownCore);

    m_tray->setContextMenu(m_trayMenu);
    connect(m_tray, &QSystemTrayIcon::activated, this, [this](QSystemTrayIcon::ActivationReason r) {
        if (r == QSystemTrayIcon::Trigger || r == QSystemTrayIcon::DoubleClick) {
            emit showWindowRequested();
        }
    });
    updateTrayMenu();
    m_tray->show();
}

void PortmasterBackend::updateTrayMenu() {
    if (!m_tray || !m_trayMenu) return;
    const bool conn = m_api->isConnected();
    const bool xrayConn = m_xrayStatusMap.value(QStringLiteral("connected")).toBool();
    const bool xrayEnabled = effectiveValue(QStringLiteral("spn/enable")).toBool(false);
    const bool xrayConnecting = !xrayConn && xrayEnabled;

    if (m_trayStatusAct) {
        if (!conn) {
            m_trayStatusAct->setText(QStringLiteral("Status: unknown"));
        } else if (m_paused) {
            m_trayStatusAct->setText(QStringLiteral("Status: Secured (PAUSED)"));
        } else {
            m_trayStatusAct->setText(QStringLiteral("Status: Secured"));
        }
    }
    const bool anyPaused = m_paused || m_vpnPaused;
    if (m_trayPauseInfoAct) {
        if (m_paused && m_vpnPaused) m_trayPauseInfoAct->setText(QStringLiteral("Portmaster and Xray VPN are paused"));
        else if (m_paused) m_trayPauseInfoAct->setText(QStringLiteral("Portmaster is paused"));
        else if (m_vpnPaused) m_trayPauseInfoAct->setText(QStringLiteral("Xray VPN is paused"));
        m_trayPauseInfoAct->setVisible(anyPaused);
    }
    if (m_trayResumeAct) m_trayResumeAct->setVisible(anyPaused);

    const bool vpnPauseAvail = (xrayConn || xrayConnecting || m_vpnPaused) && !m_paused;
    for (auto* a : {m_trayPauseVpn5Act, m_trayPauseVpn15Act, m_trayPauseVpn60Act}) {
        if (a) a->setVisible(vpnPauseAvail);
    }

    if (m_trayVpnStatusAct && m_trayVpnToggleAct) {
        if (xrayConn) {
            const QString node = m_xrayStatusMap.value(QStringLiteral("nodeName")).toString();
            m_trayVpnStatusAct->setText(node.isEmpty() ? QStringLiteral("Xray VPN: Connected") : QStringLiteral("Xray VPN: Connected (%1)").arg(node));
            m_trayVpnToggleAct->setText(QStringLiteral("Disconnect Xray VPN"));
        } else if (xrayConnecting) {
            m_trayVpnStatusAct->setText(QStringLiteral("Xray VPN: Connecting..."));
            m_trayVpnToggleAct->setText(QStringLiteral("Cancel Xray VPN"));
        } else {
            m_trayVpnStatusAct->setText(QStringLiteral("Xray VPN: Disconnected"));
            m_trayVpnToggleAct->setText(QStringLiteral("Connect Xray VPN"));
        }
    }
    if (m_trayVpnAllAppsAct) {
        m_trayVpnAllAppsAct->setChecked(globalVpn());
    }
    if (m_trayThemeSysAct) m_trayThemeSysAct->setChecked(m_trayTheme == QLatin1String("system"));
    if (m_trayThemeLightAct) m_trayThemeLightAct->setChecked(m_trayTheme == QLatin1String("light"));
    if (m_trayThemeDarkAct) m_trayThemeDarkAct->setChecked(m_trayTheme == QLatin1String("dark"));

    // Mark installed UIs normally (enabled) and removed UIs grayed out (disabled).
    bool angularInstalled = false;
    bool rustInstalled = false;
    bool qtInstalled = true;
    const QVariantList flavors = m_uiReportMap.value(QStringLiteral("flavors")).toList();
    if (!flavors.isEmpty()) {
        for (const QVariant& v : flavors) {
            const QVariantMap f = v.toMap();
            const QString id = f.value(QStringLiteral("id")).toString();
            const bool inst = f.value(QStringLiteral("installed")).toBool();
            if (id == QLatin1String("angular")) angularInstalled = inst;
            else if (id == QLatin1String("rust-wasm")) rustInstalled = inst;
            else if (id == QLatin1String("qt")) qtInstalled = inst;
        }
    } else {
        const QStringList dirs = {
            QCoreApplication::applicationDirPath(),
            QStringLiteral("/usr/lib/portmaster"),
            QStringLiteral("/opt/safing/portmaster"),
        };
        for (const QString& d : dirs) {
            if (QFile::exists(d + QStringLiteral("/portmaster.zip"))) angularInstalled = true;
            if (QFile::exists(d + QStringLiteral("/rust-ui/index.html")) ||
                QFile::exists(d + QStringLiteral("/pilot-web/index.html"))) {
                rustInstalled = true;
            }
        }
    }
    if (m_trayOpenAngularAct) {
        m_trayOpenAngularAct->setEnabled(angularInstalled);
        m_trayOpenAngularAct->setText(angularInstalled
            ? QStringLiteral("Open Angular UI")
            : QStringLiteral("Open Angular UI (not installed)"));
    }
    if (m_trayOpenRustAct) {
        m_trayOpenRustAct->setEnabled(rustInstalled);
        m_trayOpenRustAct->setText(rustInstalled
            ? QStringLiteral("Open Rust WASM UI")
            : QStringLiteral("Open Rust WASM UI (not installed)"));
    }
    if (m_trayOpenQtAct) {
        m_trayOpenQtAct->setEnabled(qtInstalled);
        m_trayOpenQtAct->setText(qtInstalled
            ? QStringLiteral("Open Qt 6 Native GUI")
            : QStringLiteral("Open Qt 6 Native GUI (not installed)"));
    }
    if (m_trayOpenBrowserAct) {
        m_trayOpenBrowserAct->setEnabled(angularInstalled || rustInstalled);
    }
}

void PortmasterBackend::updateTrayIcon() {
    if (!m_tray) return;
    QString colorName = QStringLiteral("red");
    if (m_api->isConnected()) {
        if (m_paused) {
            colorName = QStringLiteral("yellow");
        } else {
            const bool xrayConn = m_xrayStatusMap.value(QStringLiteral("connected")).toBool();
            const bool xrayEnabled = effectiveValue(QStringLiteral("spn/enable")).toBool(false);
            colorName = (xrayConn || xrayEnabled) ? QStringLiteral("blue") : QStringLiteral("green");
        }
    }
    m_tray->setIcon(loadTrayShieldIcon(colorName));
    updateTrayMenu();
}

void PortmasterBackend::onConnectionChanged(bool connected, const QString&) {
    emit connectionChanged();
    updateTrayIcon();
    if (connected) {
        m_uiPollTick = 0;
        startSubscriptions();
        refreshHttpData();
        if (!m_worldLoaded) fetchWorldMap();
    } else {
        m_historyLoaded = false;
        m_historyFetching = false;
        m_notifications.clear();
        m_connections.clear();
        m_connSeqById.clear();
        m_connHeadSeq = 0;
        m_liveBwBins.clear();
        m_liveInetBwBins.clear();
        m_lastXrayStatusBytes.clear();
        m_lastXrayNodesBytes.clear();
        m_lastXraySubsBytes.clear();
        m_lastZapretStatusBytes.clear();
        m_lastZapretProfilesBytes.clear();
        m_lastUiReportBytes.clear();
        m_lastAdminLockBytes.clear();
        rebuildNotificationsCache();
        rebuildConnectionsCache();
        rebuildAppsCache();
    }
}

void PortmasterBackend::scheduleAppsRebuild() {
    if (!m_appsTimer->isActive()) m_appsTimer->start();
}

void PortmasterBackend::scheduleAppsTickRebuild() {
    if (!m_appsTickTimer->isActive()) m_appsTickTimer->start();
}

void PortmasterBackend::scheduleSettingsRebuild() {
    if (!m_settingsTimer->isActive()) m_settingsTimer->start();
}

void PortmasterBackend::scheduleConnsRebuild() {
    if (!m_connsTimer->isActive()) m_connsTimer->start();
}

void PortmasterBackend::startSubscriptions() {
    if (m_subscribed) return;
    m_subscribed = true;

    m_api->qsub(QStringLiteral("query core:profiles/"), [this](const QString& op, const QString& key, const QJsonValue& val) {
        if (op == QLatin1String("del")) m_profiles.remove(key);
        else if (val.isObject()) m_profiles.insert(key, val.toObject());
        scheduleAppsRebuild();
    });

    m_api->qsub(QStringLiteral("query config:"), [this](const QString& op, const QString& key, const QJsonValue& val) {
        if (op == QLatin1String("del") || !val.isObject()) return;
        QString k = key;
        k.remove(QStringLiteral("config:"));
        m_settings.insert(k, val.toObject());
        scheduleSettingsRebuild();
        if (k == QLatin1String("spn/use") || k == QLatin1String("spn/enable") ||
            k == QLatin1String("xray/blockedAppsViaVpn") || k == QLatin1String("splittun/use") ||
            k == QLatin1String("zapret/enable") || k == QLatin1String("filter/defaultAction") ||
            k == QLatin1String("filter/blockInternet")) {
            scheduleAppsRebuild();
        }
    });

    m_api->qsub(QStringLiteral("query notifications:all/"), [this](const QString& op, const QString& key, const QJsonValue& val) {
        if (op == QLatin1String("del")) m_notifications.remove(key);
        else if (val.isObject()) m_notifications.insert(key, val.toObject());
        rebuildNotificationsCache();
    });

    m_api->qsub(QStringLiteral("query runtime:netquery/data/"), [this](const QString& op, const QString& key, const QJsonValue& val) {
        if (op == QLatin1String("del")) {
            QString delId = val.isObject() ? val.toObject().value(QStringLiteral("ID")).toString() : QString();
            if (delId.isEmpty()) {
                delId = key.section(QStringLiteral("netquery/data/"), -1);
            }
            if (!delId.isEmpty()) {
                auto it = m_connSeqById.constFind(delId);
                if (it != m_connSeqById.cend()) {
                    const qint64 idx = m_connHeadSeq - it.value();
                    if (idx >= 0 && static_cast<size_t>(idx) < m_connections.size()) {
                        m_connections[static_cast<size_t>(idx)].active = false;
                        scheduleConnsRebuild();
                    }
                }
            }
            return;
        }
        if (!val.isObject()) return;
        ConnRecord rec = normalizeConnRecord(val.toObject(), true);
        const QString id = rec.id;
        if (!id.isEmpty()) {
            auto it = m_connSeqById.constFind(id);
            if (it != m_connSeqById.cend()) {
                const qint64 idx = m_connHeadSeq - it.value();
                if (idx >= 0 && static_cast<size_t>(idx) < m_connections.size()) {
                    const ConnRecord& prev = m_connections[static_cast<size_t>(idx)];
                    const qint64 drx = qMax<qint64>(0, rec.rx - prev.rx);
                    const qint64 dtx = qMax<qint64>(0, rec.tx - prev.tx);
                    rec.accountedLiveRx = qMin(rec.rx, prev.accountedLiveRx + drx);
                    rec.accountedLiveTx = qMin(rec.tx, prev.accountedLiveTx + dtx);
                    if (drx > 0 || dtx > 0) {
                        const qint64 bucketTs = (QDateTime::currentSecsSinceEpoch() / 20) * 20;
                        auto& slot = m_liveBwBins[bucketTs];
                        slot.first += drx;
                        slot.second += dtx;
                        if (rec.scope.contains(QLatin1String("internet"))) {
                            auto& islot = m_liveInetBwBins[bucketTs];
                            islot.first += drx;
                            islot.second += dtx;
                        }
                        if (m_liveBwBins.size() > 400) {
                            const qint64 cutoff = bucketTs - 7200;
                            for (auto bit = m_liveBwBins.begin(); bit != m_liveBwBins.end();) {
                                if (bit.key() < cutoff) bit = m_liveBwBins.erase(bit);
                                else ++bit;
                            }
                            for (auto bit = m_liveInetBwBins.begin(); bit != m_liveInetBwBins.end();) {
                                if (bit.key() < cutoff) bit = m_liveInetBwBins.erase(bit);
                                else ++bit;
                            }
                        }
                    }
                    m_connections[static_cast<size_t>(idx)] = std::move(rec);
                    scheduleConnsRebuild();
                    return;
                }
            }
        }
        ++m_connHeadSeq;
        m_connections.push_front(std::move(rec));
        if (!id.isEmpty()) m_connSeqById.insert(id, m_connHeadSeq);
        const size_t cap = static_cast<size_t>(qMax(500, m_historyLimit));
        while (m_connections.size() > cap) {
            const qint64 tailSeq = m_connHeadSeq - static_cast<qint64>(m_connections.size() - 1);
            const QString& tailId = m_connections.back().id;
            if (!tailId.isEmpty() && m_connSeqById.value(tailId) == tailSeq) {
                m_connSeqById.remove(tailId);
            }
            m_connections.pop_back();
        }
        scheduleConnsRebuild();
    });

    m_api->qsub(QStringLiteral("query runtime:modules/core/event/restart-ui-process"), [](const QString& op, const QString&, const QJsonValue&) {
        if (op == QLatin1String("new") || op == QLatin1String("upd")) {
            QStringList args = QCoreApplication::arguments().mid(1);
            if (QProcess::startDetached(QCoreApplication::applicationFilePath(), args)) {
                qApp->quit();
            }
        }
    });
}

void PortmasterBackend::refreshHttpData() {
    if (m_demoMode || !m_api->isConnected()) return;
    const bool uiVis = m_uiWindowVisible;
    const bool needTrayStatus = hasTray();
    if (!uiVis && !needTrayStatus) return;

    // Poll /api/v1/ui/flavors every ~25s (5 x 5s) even in tray mode so removed UIs gray out live.
    if ((uiVis || needTrayStatus) && (m_uiPollTick % 5) == 0) {
        m_api->httpGet(QStringLiteral("/api/v1/ui/flavors"), [this](int code, const QByteArray& body, const QString&) {
            if (code == 200 && body != m_lastUiReportBytes) {
                m_lastUiReportBytes = body;
                m_uiReportMap = QJsonDocument::fromJson(body).object().toVariantMap();
                emit uiReportChanged();
                updateTrayMenu();
            }
        });
        if (uiVis) {
            refreshAdminLock();
            if (m_geodataHints.isEmpty()) fetchGeodataHints();
        }
    }
    ++m_uiPollTick;

    m_api->httpGet(QStringLiteral("/api/v1/xray/status"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200 && body != m_lastXrayStatusBytes) {
            m_lastXrayStatusBytes = body;
            QVariantMap st = QJsonDocument::fromJson(body).object().toVariantMap();
            if (!st.contains(QStringLiteral("nodeName"))) st.insert(QStringLiteral("nodeName"), st.value(QStringLiteral("node_name")));
            if (!st.contains(QStringLiteral("exitCountry"))) st.insert(QStringLiteral("exitCountry"), st.value(QStringLiteral("country")));
            if (!st.contains(QStringLiteral("inboundAddress"))) st.insert(QStringLiteral("inboundAddress"), st.value(QStringLiteral("inbound_address")));
            m_xrayStatusMap = std::move(st);
            rebuildMapPins();
            emit xrayChanged();
            updateTrayIcon();
        }
    });
    if (!uiVis) return;

    refreshNetworkAnalytics();

    const bool pollSlowLists = (m_uiPollTick == 1 || (m_uiPollTick % 6) == 0);

    if (pollSlowLists || m_lastXrayNodesBytes.isEmpty()) {
        m_api->httpGet(QStringLiteral("/api/v1/xray/nodes"), [this](int code, const QByteArray& body, const QString&) {
            if (code == 200 && body != m_lastXrayNodesBytes) {
                m_lastXrayNodesBytes = body;
                QVariantList out;
                const QJsonArray arr = QJsonDocument::fromJson(body).array();
                out.reserve(arr.size());
                for (const auto& v : arr) {
                    if (v.isObject()) out.append(v.toObject().toVariantMap());
                }
                m_xrayNodesList = std::move(out);
                rebuildMapPins();
                rebuildAppsCache();
                if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
                emit xrayChanged();
            }
        });
    }
    if (pollSlowLists || m_lastXraySubsBytes.isEmpty()) {
        m_api->httpGet(QStringLiteral("/api/v1/xray/subscriptions"), [this](int code, const QByteArray& body, const QString&) {
            if (code == 200 && body != m_lastXraySubsBytes) {
                m_lastXraySubsBytes = body;
                QVariantList out;
                const QJsonArray arr = QJsonDocument::fromJson(body).array();
                out.reserve(arr.size());
                for (const auto& v : arr) {
                    if (v.isObject()) {
                        QVariantMap m = v.toObject().toVariantMap();
                        m.insert(QStringLiteral("name"), QUrl::fromPercentEncoding(m.value(QStringLiteral("name")).toString().toUtf8()));
                        out.append(std::move(m));
                    }
                }
                m_xraySubsList = std::move(out);
                emit xrayChanged();
            }
        });
    }
    // Poll the xray-rust/geodata and zapret update status on startup and every ~60s (12 x 5s ticks).
    if (m_uiPollTick == 1 || (m_uiPollTick % 12) == 0) {
        fetchXrayUpdates(false);
        fetchZapretUpdates(false);
    }
    m_api->httpGet(QStringLiteral("/api/v1/zapret/status"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200 && body != m_lastZapretStatusBytes) {
            m_lastZapretStatusBytes = body;
            m_zapretStatusMap = QJsonDocument::fromJson(body).object().toVariantMap();
            emit zapretChanged();
        }
    });
    if (pollSlowLists || m_lastZapretProfilesBytes.isEmpty()) {
        m_api->httpGet(QStringLiteral("/api/v1/zapret/profiles"), [this](int code, const QByteArray& body, const QString&) {
            if (code == 200 && body != m_lastZapretProfilesBytes) {
                m_lastZapretProfilesBytes = body;
                QVariantList out;
                const QJsonArray arr = QJsonDocument::fromJson(body).array();
                out.reserve(arr.size());
                for (const auto& v : arr) {
                    if (v.isObject()) out.append(v.toObject().toVariantMap());
                }
                m_zapretProfilesList = std::move(out);
                rebuildAppsCache();
                if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
                emit zapretChanged();
            }
        });
    }
    if (m_zapretAutotuneMap.value(QStringLiteral("running")).toBool()) {
        pollZapretAutotune();
    }
    if (pollSlowLists || m_scenariosList.isEmpty()) {
        refreshScenarios();
    }
    if (!m_historyLoaded && !m_historyFetching) {
        loadHistoryFromDb(false);
    }
}

void PortmasterBackend::loadHistoryFromDb(bool forceReload) {
    if (m_demoMode || !m_api->isConnected()) return;
    if (m_historyFetching && !forceReload) return;
    m_historyFetching = true;
    ++m_historyFetchGen;
    emit historyConfigChanged();
    QVector<ConnRecord> acc;
    acc.reserve(qMin(m_historyLimit, 2000));
    fetchHistoryPage(m_historyFetchGen, QStringLiteral("main"), 0, m_historyLimit, std::move(acc));
}

void PortmasterBackend::fetchHistoryPage(int gen, const QString& db, int page, int targetLimit, QVector<ConnRecord> acc) {
    if (gen != m_historyFetchGen || !m_api->isConnected()) {
        if (gen == m_historyFetchGen) {
            m_historyFetching = false;
            emit historyConfigChanged();
        }
        return;
    }
    const int pageSize = 1000;
    const QJsonObject req{
        {QStringLiteral("databases"), QJsonArray{db}},
        {QStringLiteral("orderBy"), QJsonArray{QJsonObject{{QStringLiteral("field"), QStringLiteral("started")}, {QStringLiteral("desc"), true}}}},
        {QStringLiteral("page"), page},
        {QStringLiteral("pageSize"), pageSize},
    };
    const QByteArray payload = QJsonDocument(req).toJson(QJsonDocument::Compact);
    QPointer<PortmasterBackend> self(this);
    m_api->httpPost(QStringLiteral("/api/v1/netquery/query"), payload, QStringLiteral("application/json"),
        [self, gen, db, page, targetLimit, acc = std::move(acc)](int code, const QByteArray& body, const QString& err) mutable {
            if (!self || gen != self->m_historyFetchGen) return;
            if (code != 200) {
                qWarning("netquery/query (%s p%d) failed: http=%d err=%s", qPrintable(db), page, code, qPrintable(err));
                self->m_historyFetching = false;
                if (!acc.isEmpty()) {
                    self->m_historyLoaded = true;
                    self->mergeDbConnections(acc);
                }
                emit self->historyConfigChanged();
                return;
            }
            const bool isSessionDb = (db == QLatin1String("main"));
            const QJsonArray arr = QJsonDocument::fromJson(body).object().value(QStringLiteral("results")).toArray();
            for (const auto& v : arr) {
                if (v.isObject()) {
                    acc.append(normalizeConnRecord(v.toObject(), isSessionDb));
                }
            }
            if (!arr.isEmpty() && page == 0) {
                self->mergeDbConnections(acc);
            }
            if (arr.size() >= 1000 && acc.size() < targetLimit) {
                self->fetchHistoryPage(gen, db, page + 1, targetLimit, std::move(acc));
                return;
            }
            if (db == QLatin1String("main") && acc.size() < targetLimit) {
                self->fetchHistoryPage(gen, QStringLiteral("history"), 0, targetLimit, std::move(acc));
                return;
            }
            self->m_historyLoaded = true;
            self->m_historyFetching = false;
            self->mergeDbConnections(acc);
            emit self->historyConfigChanged();
        });
}

void PortmasterBackend::mergeDbConnections(const QVector<ConnRecord>& rows) {
    QHash<QString, int> idxById;
    idxById.reserve(static_cast<int>(m_connections.size()) + rows.size());
    for (size_t i = 0; i < m_connections.size(); ++i) {
        const QString& id = m_connections[i].id;
        if (!id.isEmpty()) idxById.insert(id, static_cast<int>(i));
    }
    for (const auto& r : rows) {
        if (r.id.isEmpty()) {
            m_connections.push_back(r);
            continue;
        }
        auto it = idxById.constFind(r.id);
        if (it == idxById.constEnd()) {
            idxById.insert(r.id, static_cast<int>(m_connections.size()));
            m_connections.push_back(r);
        }
    }
    std::stable_sort(m_connections.begin(), m_connections.end(), [](const ConnRecord& a, const ConnRecord& b) {
        return a.startedTs > b.startedTs;
    });
    const int cap = qMax(250, m_historyLimit);
    if (m_connections.size() > static_cast<size_t>(cap)) {
        m_connections.resize(static_cast<size_t>(cap));
        m_connections.shrink_to_fit();
    }
    m_connSeqById.clear();
    m_connHeadSeq = static_cast<qint64>(m_connections.size());
    m_connSeqById.reserve(static_cast<int>(m_connections.size()));
    for (size_t i = 0; i < m_connections.size(); ++i) {
        const QString& id = m_connections[i].id;
        if (!id.isEmpty()) m_connSeqById.insert(id, m_connHeadSeq - static_cast<qint64>(i));
    }
    rebuildConnectionsCache();
    scheduleAppsTickRebuild();
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
}

void PortmasterBackend::fetchWorldMap() {
    QFile resFile(QStringLiteral(":/qt/qml/Portmaster/world-50m.json"));
    if (resFile.open(QIODevice::ReadOnly)) {
        const QByteArray bytes = resFile.readAll();
        if (!bytes.isEmpty()) {
            parseWorldMapJson(bytes);
            if (m_worldLoaded) return;
        }
    }
    if (m_demoMode) return;
    m_api->httpGet(QStringLiteral("/assets/world-50m.json"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) parseWorldMapJson(body);
    });
}

void PortmasterBackend::parseWorldMapJson(const QByteArray& body) {
    const QJsonObject root = QJsonDocument::fromJson(body).object();
    const QJsonObject tr = root.value(QStringLiteral("transform")).toObject();
    const QJsonArray sc = tr.value(QStringLiteral("scale")).toArray();
    const QJsonArray tl = tr.value(QStringLiteral("translate")).toArray();
    if (sc.size() < 2 || tl.size() < 2) return;
    const double sx = sc[0].toDouble(), sy = sc[1].toDouble();
    const double tx = tl[0].toDouble(), ty = tl[1].toDouble();

    const QJsonArray arcs = root.value(QStringLiteral("arcs")).toArray();

    auto decodeRing = [&](const QJsonArray& ring, double& bMinX, double& bMinY, double& bMaxX, double& bMaxY) -> QVariantList {
        QVariantList out;
        QVariantList polyPts;
        double prevLon = 0.0;
        bool hasPrev = false;

        auto flushPoly = [&]() {
            if (polyPts.size() >= 6) out.append(QVariant::fromValue(polyPts));
            polyPts.clear();
        };

        for (const auto& idxVal : ring) {
            int idx = idxVal.toInt();
            bool rev = idx < 0;
            int realIdx = rev ? ~idx : idx;
            if (realIdx < 0 || realIdx >= arcs.size()) continue;
            const QJsonArray raw = arcs[realIdx].toArray();
            QVector<QPair<double, double>> pts;
            pts.reserve(raw.size());
            qint64 qx = 0, qy = 0;
            for (const auto& pVal : raw) {
                const QJsonArray pa = pVal.toArray();
                qx += pa[0].toInteger();
                qy += pa[1].toInteger();
                pts.append({qy * sy + ty, qx * sx + tx});
            }
            if (rev) std::reverse(pts.begin(), pts.end());
            for (const auto& ll : pts) {
                if (ll.first < -60.0) {
                    flushPoly();
                    hasPrev = false;
                    continue;
                }
                if (hasPrev && std::abs(ll.second - prevLon) > 100.0) {
                    flushPoly();
                }
                QPointF np = projectNormalized(ll.first, ll.second);
                polyPts.append(np.x());
                polyPts.append(np.y());
                bMinX = qMin(bMinX, np.x());
                bMinY = qMin(bMinY, np.y());
                bMaxX = qMax(bMaxX, np.x());
                bMaxY = qMax(bMaxY, np.y());
                prevLon = ll.second;
                hasPrev = true;
            }
        }
        flushPoly();
        return out;
    };

    auto decodeRings = [&](const QJsonArray& rings, double& bMinX, double& bMinY, double& bMaxX, double& bMaxY) -> QVariantList {
        // Decode every ring (outer boundary and interior holes such as Lesotho inside ZA)
        // so complex boundaries never lose enclaves or split coastlines.
        QVariantList allParts;
        for (const auto& rv : rings) {
            const QVariantList parts = decodeRing(rv.toArray(), bMinX, bMinY, bMaxX, bMaxY);
            for (const auto& p : parts) allParts.append(p);
        }
        return allParts;
    };

    m_countryNames.clear();
    QVariantList countries;
    const QJsonArray geoms = root.value(QStringLiteral("objects")).toObject().value(QStringLiteral("countries")).toObject().value(QStringLiteral("geometries")).toArray();
    for (const auto& gVal : geoms) {
        const QJsonObject g = gVal.toObject();
        const QJsonObject props = g.value(QStringLiteral("properties")).toObject();
        const QString iso = props.value(QStringLiteral("iso_a2")).toString().trimmed().toUpper();
        if (iso == QLatin1String("AQ")) continue;
        const QString name = props.value(QStringLiteral("name")).toString();
        const QString hitKey = (iso.isEmpty() || iso == QLatin1String("-99"))
            ? (QStringLiteral("_N_") + name)
            : iso;
        if (!iso.isEmpty() && iso != QLatin1String("-99") && !name.isEmpty()) {
            m_countryNames.insert(iso, name);
        }
        const QString gtype = g.value(QStringLiteral("type")).toString();
        const QJsonArray gArcs = g.value(QStringLiteral("arcs")).toArray();

        double bMinX = 1.0, bMinY = 1.0, bMaxX = 0.0, bMaxY = 0.0;
        QVariantList cPolys;
        if (gtype == QLatin1String("Polygon")) {
            cPolys.append(decodeRings(gArcs, bMinX, bMinY, bMaxX, bMaxY));
        } else if (gtype == QLatin1String("MultiPolygon")) {
            for (const auto& polyVal : gArcs) {
                cPolys.append(decodeRings(polyVal.toArray(), bMinX, bMinY, bMaxX, bMaxY));
            }
        }
        if (!cPolys.isEmpty()) {
            countries.append(QVariantMap{
                {QStringLiteral("code"), iso},
                {QStringLiteral("hitKey"), hitKey},
                {QStringLiteral("name"), name},
                {QStringLiteral("minX"), bMinX},
                {QStringLiteral("minY"), bMinY},
                {QStringLiteral("maxX"), bMaxX},
                {QStringLiteral("maxY"), bMaxY},
                {QStringLiteral("polygons"), cPolys},
            });
        }
    }

    m_worldPolygons.clear();
    m_worldPolygons.squeeze();
    m_worldCountries = countries;
    m_worldHitIndex.clear();
    m_worldHitIndex.reserve(countries.size());
    for (const QVariant& cv : countries) {
        const QVariantMap cm = cv.toMap();
        WorldCountryHit entry;
        entry.code = cm.value(QStringLiteral("code")).toString();
        entry.hitKey = cm.value(QStringLiteral("hitKey")).toString();
        entry.name = cm.value(QStringLiteral("name")).toString();
        entry.minX = cm.value(QStringLiteral("minX")).toDouble();
        entry.maxX = cm.value(QStringLiteral("maxX")).toDouble();
        entry.minY = cm.value(QStringLiteral("minY")).toDouble();
        entry.maxY = cm.value(QStringLiteral("maxY")).toDouble();
        const QVariantList polys = cm.value(QStringLiteral("polygons")).toList();
        entry.polygons.reserve(polys.size());
        for (const QVariant& pv : polys) {
            const QVariantList ringList = pv.toList();
            QVector<QVector<double>> rings;
            if (!ringList.isEmpty() && ringList.first().metaType().id() != QMetaType::QVariantList) {
                QVector<double> pts;
                pts.reserve(ringList.size());
                for (const QVariant& x : ringList) pts.append(x.toDouble());
                rings.append(std::move(pts));
            } else {
                rings.reserve(ringList.size());
                for (const QVariant& rv : ringList) {
                    const QVariantList ptsList = rv.toList();
                    QVector<double> pts;
                    pts.reserve(ptsList.size());
                    for (const QVariant& x : ptsList) pts.append(x.toDouble());
                    rings.append(std::move(pts));
                }
            }
            entry.polygons.append(std::move(rings));
        }
        m_worldHitIndex.append(std::move(entry));
    }
    m_worldLoaded = true;
    emit worldMapReady();
}

QVariantMap PortmasterBackend::hitTestMapCountry(double nx, double ny) const {
    for (const auto& c : m_worldHitIndex) {
        if (nx < c.minX || nx > c.maxX || ny < c.minY || ny > c.maxY) continue;
        for (const auto& polyRings : c.polygons) {
            int hits = 0;
            for (const auto& pts : polyRings) {
                const int n = pts.size();
                if (n < 6) continue;
                bool inside = false;
                for (int i = 0, j = n - 2; i < n; j = i, i += 2) {
                    const double xi = pts[i], yi = pts[i + 1];
                    const double xj = pts[j], yj = pts[j + 1];
                    const double dy = yj - yi;
                    const bool intersect = ((yi > ny) != (yj > ny)) &&
                        (nx < (xj - xi) * (ny - yi) / (std::abs(dy) < 1e-12 ? 1e-12 : dy) + xi);
                    if (intersect) inside = !inside;
                }
                if (inside) ++hits;
            }
            if ((hits % 2) == 1) {
                return QVariantMap{
                    {QStringLiteral("code"), c.code},
                    {QStringLiteral("hitKey"), c.hitKey},
                    {QStringLiteral("name"), c.name},
                };
            }
        }
    }
    return QVariantMap{};
}

void PortmasterBackend::rebuildMapPins() {
    struct PinCluster {
        QString country;
        double lat = 0.0;
        double lon = 0.0;
        int count = 0;
        QString firstId;
        bool active = false;
    };
    QMap<QString, PinCluster> clusters;
    const QString activeId = m_xrayStatusMap.value(QStringLiteral("nodeId")).toString();
    const bool isConn = m_xrayStatusMap.value(QStringLiteral("connected")).toBool();

    for (const auto& nv : m_xrayNodesList) {
        const QVariantMap n = nv.toMap();
        QString cc = n.value(QStringLiteral("country")).toString().trimmed().toUpper();
        if (cc.isEmpty()) cc = QStringLiteral("??");

        double lat = n.value(QStringLiteral("latitude")).toDouble();
        double lon = n.value(QStringLiteral("longitude")).toDouble();
        if (qAbs(lat) <= 0.01 && qAbs(lon) <= 0.01) {
            if (!lookupCountry(cc, lat, lon)) continue;
        }
        const int latB = static_cast<int>(qRound(lat / 1.5));
        const int lonB = static_cast<int>(qRound(lon / 1.5));
        const QString cKey = QStringLiteral("%1:%2:%3").arg(cc).arg(latB).arg(lonB);

        const QString nid = n.value(QStringLiteral("id")).toString();
        const bool nodeActive = isConn && (nid == activeId);
        auto it = clusters.find(cKey);
        if (it == clusters.end()) {
            clusters.insert(cKey, PinCluster{cc, lat, lon, 1, nid, nodeActive});
        } else {
            it->count += 1;
            if (nodeActive) {
                it->active = true;
                it->lat = lat;
                it->lon = lon;
                it->firstId = nid;
            }
        }
    }

    m_mapPinsCache.clear();
    for (auto it = clusters.cbegin(); it != clusters.cend(); ++it) {
        const PinCluster& cl = it.value();
        const QPointF p = projectNormalized(cl.lat, cl.lon);
        m_mapPinsCache.append(QVariantMap{
            {QStringLiteral("country"), cl.country},
            {QStringLiteral("count"), cl.count},
            {QStringLiteral("firstNodeId"), cl.firstId},
            {QStringLiteral("active"), cl.active},
            {QStringLiteral("nx"), p.x()},
            {QStringLiteral("ny"), p.y()},
        });
    }
}

void PortmasterBackend::setOnlyNowApps(bool onlyNow) {
    if (m_onlyNowApps == onlyNow) return;
    m_onlyNowApps = onlyNow;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("onlyNowApps"), m_onlyNowApps);
    rebuildAppsCache();
}

void PortmasterBackend::setDashboardChartInternetOnly(bool internetOnly) {
    if (m_dashboardChartInternetOnly == internetOnly) return;
    m_dashboardChartInternetOnly = internetOnly;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("dashboardChartInternetOnly"), m_dashboardChartInternetOnly);
    rebuildConnectionsCache();
}

void PortmasterBackend::setDashboardMapActiveOnly(bool activeOnly) {
    if (m_dashboardMapActiveOnly == activeOnly) return;
    m_dashboardMapActiveOnly = activeOnly;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("dashboardMapActiveOnly"), m_dashboardMapActiveOnly);
    rebuildConnectionsCache();
}

void PortmasterBackend::setChartDataMode(bool dataMode) {
    if (m_chartDataMode == dataMode) return;
    m_chartDataMode = dataMode;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("chartDataMode"), m_chartDataMode);
    emit chartDataModeChanged();
}

void PortmasterBackend::setAppChartInternetOnly(bool internetOnly) {
    if (m_appChartInternetOnly == internetOnly) return;
    m_appChartInternetOnly = internetOnly;
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
}

void PortmasterBackend::setUiWindowVisible(bool visible) {
    if (m_uiWindowVisible == visible) return;
    m_uiWindowVisible = visible;
    if (visible) {
        if (m_appsDirty) {
            m_appsDirty = false;
            rebuildAppsCache();
        }
        if (m_connsDirty) {
            m_connsDirty = false;
            rebuildConnectionsCache();
        } else if (!m_demoMode) {
            rebuildChartBinsOnly();
        }
        if (!m_demoMode && m_api->isConnected()) {
            refreshHttpData();
        }
    }
}

static QString resolveXrayNodeName(const QVariantList& nodes, const QString& nodeId) {
    if (nodeId.isEmpty()) return QString();
    for (const QVariant& nv : nodes) {
        const QVariantMap m = nv.toMap();
        if (m.value(QStringLiteral("id")).toString() == nodeId) {
            const QString name = m.value(QStringLiteral("name")).toString();
            return name.isEmpty() ? nodeId.left(8) : name;
        }
    }
    return nodeId.left(8);
}

static QString resolveZapretProfileName(const QVariantList& profiles, const QString& profileId) {
    if (profileId.isEmpty()) return QString();
    for (const QVariant& pv : profiles) {
        const QVariantMap m = pv.toMap();
        if (m.value(QStringLiteral("id")).toString() == profileId) {
            const QString name = m.value(QStringLiteral("name")).toString();
            return name.isEmpty() ? profileId : name;
        }
    }
    return profileId;
}

void PortmasterBackend::rebuildAppsCache() {
    if (!m_uiWindowVisible) {
        m_appsDirty = true;
        return;
    }
    m_appsDirty = false;
    bool gVpn = globalVpn();
    bool gSplit = globalSplit();
    bool blockedViaVpn = effectiveValue(QStringLiteral("xray/blockedAppsViaVpn")).toBool(false);
    bool spnEnabled = effectiveValue(QStringLiteral("spn/enable")).toBool(false);
    m_activeAppsCache.clear();
    m_offlineAppsCache.clear();
    m_allAppsCache.clear();
    m_allAppsCache.reserve(m_profiles.size());

    // Single linear pass over connections so we avoid O(profiles * connections) scans.
    struct ConnAgg {
        int total = 0;
        int sessionTotal = 0;
        int alive = 0;
        int blocked = 0;
        int xrayLive = 0;
        int directLive = 0;
        int blockedLive = 0;
        int xraySession = 0;
        int directSession = 0;
        int blockedSession = 0;
        qint64 sumRx = 0;
        qint64 sumTx = 0;
        qint64 maxStartedTs = 0;
    };
    QHash<QString, ConnAgg> aggById;
    QHash<QString, ConnAgg> aggByName;
    aggById.reserve(128);
    aggByName.reserve(128);

    for (const auto& c : m_connections) {
        const QString& cp = c.profile;
        QString scopedCp = cp;
        if (scopedCp.startsWith(QLatin1String("core:profiles/"))) {
            scopedCp = scopedCp.mid(14);
        }
        if (!scopedCp.isEmpty() && !scopedCp.contains('/')) {
            scopedCp = QStringLiteral("local/") + scopedCp;
        }
        const QString pName = c.profileName.toLower();
        const qint64 rxVal = c.rx;
        const qint64 txVal = c.tx;
        const bool isAlive = c.active;
        const bool inSession = isAlive || c.session;
        const QString& vd = c.verdict;
        const bool isBlk = (vd == QLatin1String("block") || vd == QLatin1String("drop") || vd == QLatin1String("failed"));
        const bool isXray = !isBlk && (c.tunneled || vd == QLatin1String("tunneled"));
        const bool isDirect = !isBlk && !isXray && (vd == QLatin1String("accept") || vd == QLatin1String("splittun"));

        auto accum = [&](ConnAgg& a) {
            ++a.total;
            if (inSession) {
                ++a.sessionTotal;
                if (isBlk) ++a.blockedSession;
                else if (isXray) ++a.xraySession;
                else if (isDirect) ++a.directSession;
            }
            a.sumRx += rxVal;
            a.sumTx += txVal;
            if (c.startedTs > a.maxStartedTs) a.maxStartedTs = c.startedTs;
            if (isAlive) {
                ++a.alive;
                if (isBlk) ++a.blockedLive;
                else if (isXray) ++a.xrayLive;
                else if (isDirect) ++a.directLive;
            }
            if (isBlk) ++a.blocked;
        };
        if (!scopedCp.isEmpty()) accum(aggById[scopedCp]);
        else if (!pName.isEmpty()) accum(aggByName[pName]);
    }

    QVector<QPair<QString, QJsonObject>> sorted;
    sorted.reserve(m_profiles.size());
    for (auto it = m_profiles.cbegin(); it != m_profiles.cend(); ++it) {
        const QJsonObject& p = it.value();
        const QString src = p.value(QStringLiteral("Source")).toString();
        const QString pid = p.value(QStringLiteral("ID")).toString();
        if (src == QLatin1String("special") || pid == QLatin1String("global-config") || pid.isEmpty()) {
            continue;
        }
        sorted.append({it.key(), p});
    }
    std::sort(sorted.begin(), sorted.end(), [](const auto& a, const auto& b) {
        QString na = a.second.value(QStringLiteral("Name")).toString(a.second.value(QStringLiteral("ID")).toString()).toLower();
        QString nb = b.second.value(QStringLiteral("Name")).toString(b.second.value(QStringLiteral("ID")).toString()).toLower();
        return na < nb;
    });

    for (const auto& pair : sorted) {
        const QString& key = pair.first;
        const QJsonObject& p = pair.second;
        QString id = p.value(QStringLiteral("ID")).toString();
        QString name = p.value(QStringLiteral("Name")).toString(id);
        QString path = p.value(QStringLiteral("PresentationPath")).toString();
        if (path.isEmpty()) path = p.value(QStringLiteral("LinkedPath")).toString();
        QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();

        QString globalAction = effectiveValue(QStringLiteral("filter/defaultAction")).toString(QStringLiteral("permit"));
        QString defAct = readProfileCfg(cfg, QStringLiteral("filter/defaultAction")).toString(globalAction);
        QJsonValue blkNetVal = readProfileCfg(cfg, QStringLiteral("filter/blockInternet"));
        bool appBlkNet = blkNetVal.isUndefined() || blkNetVal.isNull() ? blockInternet() : jsonToBool(blkNetVal);
        QJsonValue vpnVal = readProfileCfg(cfg, QStringLiteral("spn/use"));
        QString xrayNodeId = readProfileCfg(cfg, QStringLiteral("spn/xrayNodeId")).toString().trimmed();
        QString xrayNodeName = resolveXrayNodeName(m_xrayNodesList, xrayNodeId);
        QString vpnMode = vpnVal.isBool() ? (vpnVal.toBool() ? QStringLiteral("vpn") : QStringLiteral("direct")) : QStringLiteral("default");
        const bool rawVpn = vpnVal.isBool() ? vpnVal.toBool() : (!xrayNodeId.isEmpty() || gVpn);
        const bool isBlockedPolicy = appBlkNet || defAct == QLatin1String("block");
        bool effectiveVpn = isBlockedPolicy ? (blockedViaVpn && spnEnabled && rawVpn) : rawVpn;

        QJsonValue stVal = readProfileCfg(cfg, QStringLiteral("splittun/use"));
        QString splitMode = stVal.isBool() ? (stVal.toBool() ? QStringLiteral("on") : QStringLiteral("off")) : QStringLiteral("default");
        bool effectiveSplit = stVal.isBool() ? stVal.toBool() : gSplit;

        const QString zapModeRaw = readProfileCfg(cfg, QStringLiteral("zapret/mode")).toString().trimmed().toLower();
        const QString zapretMode = (zapModeRaw == QLatin1String("enabled") || zapModeRaw == QLatin1String("disabled"))
            ? zapModeRaw
            : QStringLiteral("default");
        const QString zapretProfileId = readProfileCfg(cfg, QStringLiteral("zapret/profileId")).toString().trimmed();
        const QString zapretProfileName = resolveZapretProfileName(m_zapretProfilesList, zapretProfileId);
        const QString zapretCustomArgs = readProfileCfg(cfg, QStringLiteral("zapret/customArgs")).toString().trimmed();

        int liveActive = p.value(QStringLiteral("Stats")).toObject().value(QStringLiteral("ConnectionsCount")).toInt(0);
        qint64 rx = static_cast<qint64>(p.value(QStringLiteral("Stats")).toObject().value(QStringLiteral("BytesReceived")).toDouble());
        qint64 tx = static_cast<qint64>(p.value(QStringLiteral("Stats")).toObject().value(QStringLiteral("BytesSent")).toDouble());
        int totalSeen = 0, sessionSeen = 0, blockedSeen = 0;
        int xrayLive = 0, directLive = 0, blockedLive = 0;
        int xraySession = 0, directSession = 0, blockedSession = 0;
        qint64 lastConnTs = 0;

        auto applyAgg = [&](const ConnAgg& agg) {
            totalSeen = agg.total;
            sessionSeen = agg.sessionTotal;
            blockedSeen = agg.blocked;
            liveActive += agg.alive;
            xrayLive = agg.xrayLive;
            directLive = agg.directLive;
            blockedLive = agg.blockedLive;
            xraySession = agg.xraySession;
            directSession = agg.directSession;
            blockedSession = agg.blockedSession;
            rx = qMax(rx, agg.sumRx);
            tx = qMax(tx, agg.sumTx);
            lastConnTs = qMax(lastConnTs, agg.maxStartedTs);
        };

        const QString srcPrefix = p.value(QStringLiteral("Source")).toString(QStringLiteral("local"));
        const QString scopedLookup = QStringLiteral("%1/%2").arg(srcPrefix, id);
        auto idIt = aggById.constFind(scopedLookup);
        if (idIt == aggById.constEnd()) {
            idIt = aggById.constFind(id);
        }
        if (idIt != aggById.constEnd()) {
            applyAgg(*idIt);
        } else if (!name.isEmpty()) {
            auto nIt = aggByName.constFind(name.toLower());
            if (nIt != aggByName.constEnd()) {
                applyAgg(*nIt);
            }
        }
        const int xrayCount = m_onlyNowApps ? xrayLive : xraySession;
        const int directCount = m_onlyNowApps ? directLive : directSession;
        const int blockedCount = m_onlyNowApps ? blockedLive : blockedSession;
        const bool isSessionActive = liveActive > 0 || sessionSeen > 0;
        const bool showInActive = m_onlyNowApps ? (liveActive > 0) : isSessionActive;

        const bool hasIcon = hasCachedIcon(key);
        if (!hasIcon) queueIconResolve(key, showInActive);
        const QString iconKey = QString::fromUtf8(QUrl::toPercentEncoding(key));
        const QString avatarColor = appAvatarColor(id.isEmpty() ? name : id);
        const qint64 createdTs = static_cast<qint64>(p.value(QStringLiteral("Created")).toDouble(0));
        const qint64 lastEditedTs = static_cast<qint64>(p.value(QStringLiteral("LastEdited")).toDouble(0));
        if (lastConnTs <= 0) lastConnTs = lastEditedTs;
        QString dirSeedPath = path;
        if (dirSeedPath.isEmpty()) {
            for (const auto& fpv : p.value(QStringLiteral("Fingerprints")).toArray()) {
                const auto fpo = fpv.toObject();
                if (fpo.value(QStringLiteral("Type")).toString() == QLatin1String("path")) {
                    dirSeedPath = fpo.value(QStringLiteral("Value")).toString();
                    if (!dirSeedPath.isEmpty()) break;
                }
            }
        }
        const QString parentDir = extractParentDirQt(dirSeedPath);
        const QString dirColor = hashDirColorQt(parentDir);

        QVariantMap item{
            {QStringLiteral("key"), key},
            {QStringLiteral("id"), id},
            {QStringLiteral("source"), p.value(QStringLiteral("Source")).toString(QStringLiteral("local"))},
            {QStringLiteral("name"), name},
            {QStringLiteral("initials"), name.left(2).toUpper()},
            {QStringLiteral("hasIcon"), hasIcon},
            {QStringLiteral("iconKey"), iconKey},
            {QStringLiteral("avatarColor"), avatarColor},
            {QStringLiteral("path"), path},
            {QStringLiteral("parentDir"), parentDir},
            {QStringLiteral("dirColor"), dirColor},
            {QStringLiteral("createdTs"), createdTs},
            {QStringLiteral("lastConnTs"), lastConnTs},
            {QStringLiteral("action"), defAct},
            {QStringLiteral("blockInternet"), appBlkNet},
            {QStringLiteral("vpnMode"), vpnMode},
            {QStringLiteral("xrayNodeId"), xrayNodeId},
            {QStringLiteral("xrayNodeName"), xrayNodeName},
            {QStringLiteral("effectiveVpn"), effectiveVpn},
            {QStringLiteral("splitMode"), splitMode},
            {QStringLiteral("effectiveSplit"), effectiveSplit},
            {QStringLiteral("zapretMode"), zapretMode},
            {QStringLiteral("zapretProfileId"), zapretProfileId},
            {QStringLiteral("zapretProfileName"), zapretProfileName},
            {QStringLiteral("zapretCustomArgs"), zapretCustomArgs},
            {QStringLiteral("hasCustom"), !cfg.isEmpty()},
            {QStringLiteral("internal"), p.value(QStringLiteral("Internal")).toBool(false)},
            {QStringLiteral("alive"), liveActive},
            {QStringLiteral("xrayCount"), xrayCount},
            {QStringLiteral("directCount"), directCount},
            {QStringLiteral("blockedCount"), blockedCount},
            {QStringLiteral("sessionConns"), sessionSeen},
            {QStringLiteral("totalConns"), totalSeen},
            {QStringLiteral("blockedConns"), blockedSeen},
            {QStringLiteral("rxBytes"), rx},
            {QStringLiteral("txBytes"), tx},
            {QStringLiteral("rxStr"), formatBytes(rx)},
            {QStringLiteral("txStr"), formatBytes(tx)},
        };
        m_allAppsCache.append(item);
        if (showInActive) m_activeAppsCache.append(item);
        else m_offlineAppsCache.append(item);
    }
    int sideXray = 0, sideDirect = 0, sideBlocked = 0;
    for (const QVariant& av : m_activeAppsCache) {
        const QVariantMap m = av.toMap();
        sideXray += m.value(QStringLiteral("xrayCount")).toInt();
        sideDirect += m.value(QStringLiteral("directCount")).toInt();
        sideBlocked += m.value(QStringLiteral("blockedCount")).toInt();
    }
    m_sideXrayTotal = sideXray;
    m_sideDirectTotal = sideDirect;
    m_sideBlockedTotal = sideBlocked;
    std::sort(m_activeAppsCache.begin(), m_activeAppsCache.end(), [](const QVariant& a, const QVariant& b) {
        const auto ma = a.toMap();
        const auto mb = b.toMap();
        int aa = ma.value(QStringLiteral("alive")).toInt();
        int ab = mb.value(QStringLiteral("alive")).toInt();
        if ((aa > 0) != (ab > 0)) return aa > ab;
        if (aa != ab) return aa > ab;
        int sa = ma.value(QStringLiteral("sessionConns")).toInt();
        int sb = mb.value(QStringLiteral("sessionConns")).toInt();
        if (sa != sb) return sa > sb;
        return ma.value(QStringLiteral("name")).toString().toLower() < mb.value(QStringLiteral("name")).toString().toLower();
    });
    {
        QVector<QVariantMap> byTraffic;
        byTraffic.reserve(64);
        for (const QVariant& v : m_allAppsCache) {
            const QVariantMap m = v.toMap();
            const qint64 tot = m.value(QStringLiteral("rxBytes")).toLongLong() + m.value(QStringLiteral("txBytes")).toLongLong();
            if (tot > 0) byTraffic.append(m);
        }
        std::sort(byTraffic.begin(), byTraffic.end(), [](const QVariantMap& a, const QVariantMap& b) {
            const qint64 ta = a.value(QStringLiteral("rxBytes")).toLongLong() + a.value(QStringLiteral("txBytes")).toLongLong();
            const qint64 tb = b.value(QStringLiteral("rxBytes")).toLongLong() + b.value(QStringLiteral("txBytes")).toLongLong();
            return ta > tb;
        });
        m_topTrafficApps.clear();
        for (int i = 0; i < byTraffic.size() && i < 6; ++i) {
            QVariantMap m = byTraffic[i];
            const qint64 tot = m.value(QStringLiteral("rxBytes")).toLongLong() + m.value(QStringLiteral("txBytes")).toLongLong();
            m.insert(QStringLiteral("totalStr"), formatBytes(tot));
            m_topTrafficApps.append(std::move(m));
        }
        syncAppsModels();
        emit appsChanged();
    }
}

AppListModel::AppListModel(QObject* parent) : QAbstractListModel(parent) {}

int AppListModel::rowCount(const QModelIndex& parent) const {
    return parent.isValid() ? 0 : m_items.size();
}

QVariant AppListModel::data(const QModelIndex& index, int role) const {
    if (!index.isValid() || index.row() < 0 || index.row() >= m_items.size()) return QVariant();
    if (role == AppDataRole) return m_items.at(index.row());
    return QVariant();
}

QHash<int, QByteArray> AppListModel::roleNames() const {
    static const QHash<int, QByteArray> roles{{AppDataRole, "appData"}};
    return roles;
}

void AppListModel::syncItems(const QVector<QVariantMap>& next) {
    if (next.size() == m_items.size()) {
        bool sameKeys = true;
        for (int i = 0; i < next.size(); ++i) {
            if (m_items[i].value(QStringLiteral("key")) != next[i].value(QStringLiteral("key"))) {
                sameKeys = false;
                break;
            }
        }
        if (sameKeys) {
            for (int i = 0; i < next.size(); ++i) {
                if (m_items[i] != next[i]) {
                    m_items[i] = next[i];
                    const QModelIndex idx = index(i);
                    emit dataChanged(idx, idx, {AppDataRole});
                }
            }
            return;
        }
    }
    const int prevCount = m_items.size();
    beginResetModel();
    m_items = next;
    endResetModel();
    if (m_items.size() != prevCount) emit countChanged();
}

void PortmasterBackend::setAppsFilter(const QString& searchQuery, const QString& routingFilter, bool sortByFolder) {
    const QString q = searchQuery.trimmed().toLower();
    const QString rf = routingFilter.isEmpty() ? QStringLiteral("all") : routingFilter;
    if (m_appsSearchQuery == q && m_appsRoutingFilter == rf && m_appsSortByFolder == sortByFolder) {
        return;
    }
    m_appsSearchQuery = q;
    m_appsRoutingFilter = rf;
    m_appsSortByFolder = sortByFolder;
    syncAppsModels();
}

void PortmasterBackend::syncAppsModels() {
    auto matches = [&](const QVariantMap& app) -> bool {
        if (!m_appsSearchQuery.isEmpty()) {
            const QString n = app.value(QStringLiteral("name")).toString().toLower();
            const QString p = app.value(QStringLiteral("path")).toString().toLower();
            if (!n.contains(m_appsSearchQuery) && !p.contains(m_appsSearchQuery)) return false;
        }
        const int alive = app.value(QStringLiteral("alive")).toInt();
        const int sess = app.value(QStringLiteral("sessionConns")).toInt();
        if (m_appsRoutingFilter == QLatin1String("active")) {
            return m_onlyNowApps ? (alive > 0) : (alive > 0 || sess > 0);
        }
        if (m_appsRoutingFilter == QLatin1String("offline")) {
            return m_onlyNowApps ? (alive <= 0) : (alive <= 0 && sess <= 0);
        }
        if (m_appsRoutingFilter == QLatin1String("vpn")) {
            return app.value(QStringLiteral("effectiveVpn")).toBool();
        }
        if (m_appsRoutingFilter == QLatin1String("blocked")) {
            return app.value(QStringLiteral("blockInternet")).toBool()
                || app.value(QStringLiteral("action")).toString() == QLatin1String("block");
        }
        return true;
    };

    QVector<QVariantMap> act;
    QVector<QVariantMap> main;
    act.reserve(m_activeAppsCache.size());
    for (const QVariant& v : m_activeAppsCache) {
        const QVariantMap m = v.toMap();
        if (matches(m)) act.append(m);
    }
    const QVariantList& srcMain = (m_appsRoutingFilter == QLatin1String("all")) ? m_offlineAppsCache : m_allAppsCache;
    main.reserve(srcMain.size());
    for (const QVariant& v : srcMain) {
        const QVariantMap m = v.toMap();
        if (matches(m)) main.append(m);
    }

    if (m_appsSortByFolder) {
        auto cmpFolder = [](const QVariantMap& a, const QVariantMap& b) {
            const QString da = a.value(QStringLiteral("parentDir")).toString().toLower();
            const QString db = b.value(QStringLiteral("parentDir")).toString().toLower();
            if (da != db) {
                if (da.isEmpty()) return false;
                if (db.isEmpty()) return true;
                return da < db;
            }
            return a.value(QStringLiteral("name")).toString().toLower() < b.value(QStringLiteral("name")).toString().toLower();
        };
        std::sort(act.begin(), act.end(), cmpFolder);
        std::sort(main.begin(), main.end(), cmpFolder);
    }

    if (m_activeAppsModel) m_activeAppsModel->syncItems(act);
    if (m_mainAppsModel) m_mainAppsModel->syncItems(main);
}

void PortmasterBackend::selectApp(const QString& scopedKey) {
    QString resolved = scopedKey;
    if (!resolved.isEmpty() && !m_profiles.contains(resolved)) {
        const QString prefixed = QStringLiteral("core:profiles/") + resolved;
        if (m_profiles.contains(prefixed)) {
            resolved = prefixed;
        } else {
            const QString idPart = resolved.contains(QLatin1Char('/'))
                ? resolved.section(QLatin1Char('/'), -1)
                : resolved;
            for (auto it = m_profiles.cbegin(); it != m_profiles.cend(); ++it) {
                const QJsonObject obj = it.value();
                if (obj.value(QStringLiteral("ID")).toString().compare(idPart, Qt::CaseInsensitive) == 0
                    || obj.value(QStringLiteral("Name")).toString().compare(idPart, Qt::CaseInsensitive) == 0) {
                    resolved = it.key();
                    break;
                }
            }
        }
    }
    m_selectedProfileKey = resolved;
    rebuildSelectedAppCache();
    rebuildSelectedAppAnalytics();
}

QString PortmasterBackend::formatBytesShort(qint64 bytes) const {
    return formatBytesStatic(bytes);
}

void PortmasterBackend::rebuildSelectedAppAnalytics() {
    m_selectedAppAnalyticsMap.clear();
    if (!m_selectedProfileKey.isEmpty()) {
        QString normSel = m_selectedProfileKey;
        if (normSel.startsWith(QStringLiteral("core:profiles/"))) {
            normSel = normSel.mid(QStringLiteral("core:profiles/").size());
        }
        const QVariantList apps = m_networkAnalyticsMap.value(QStringLiteral("apps")).toList();
        for (const auto& item : apps) {
            const QVariantMap m = item.toMap();
            QString k = m.value(QStringLiteral("profileKey")).toString();
            if (k.startsWith(QStringLiteral("core:profiles/"))) {
                k = k.mid(QStringLiteral("core:profiles/").size());
            }
            if (k == normSel) {
                m_selectedAppAnalyticsMap = m;
                break;
            }
        }
    }
    emit networkAnalyticsChanged();
}

void PortmasterBackend::refreshNetworkAnalytics() {
    if (m_demoMode || !m_api->isConnected()) return;
    m_api->httpGet(QStringLiteral("/api/v1/analytics/network"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200 && body != m_lastAnalyticsBytes) {
            m_lastAnalyticsBytes = body;
            m_networkAnalyticsMap = QJsonDocument::fromJson(body).object().toVariantMap();
            rebuildSelectedAppAnalytics();
        }
    });
}

void PortmasterBackend::resetNetworkAnalytics() {
    if (m_demoMode || !m_api->isConnected()) return;
    m_api->httpPost(QStringLiteral("/api/v1/analytics/reset"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray&, const QString& err) {
            if (code == 200) {
                m_lastAnalyticsBytes.clear();
                refreshNetworkAnalytics();
            } else {
                emit toastMessage(m_ru ? QStringLiteral("Аналитика") : QStringLiteral("Analytics"),
                                  err.isEmpty() ? QStringLiteral("HTTP ") + QString::number(code) : err, true);
            }
        });
}

void PortmasterBackend::setEbpfPreHandshake(bool enabled) {
    if (m_demoMode || !m_api->isConnected()) return;
    QJsonObject obj;
    obj.insert(QStringLiteral("enabled"), enabled);
    m_api->httpPost(QStringLiteral("/api/v1/analytics/ebpf"),
        QJsonDocument(obj).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this](int code, const QByteArray&, const QString& err) {
            if (code == 200) {
                m_lastAnalyticsBytes.clear();
                refreshNetworkAnalytics();
            } else {
                emit toastMessage(QStringLiteral("eBPF"),
                                  err.isEmpty() ? QStringLiteral("HTTP ") + QString::number(code) : err, true);
            }
        });
}

void PortmasterBackend::rebuildSelectedAppCache() {
    m_selectedAppConns.clear();
    m_selectedAppSettings.clear();
    m_selectedAppChartBins.clear();
    m_selectedAppInetAllowed = 0;
    m_selectedAppInetBlocked = 0;
    m_selectedAppAllAllowed = 0;
    m_selectedAppAllBlocked = 0;
    if (!m_profiles.contains(m_selectedProfileKey)) {
        m_selectedAppMap.clear();
        emit selectedAppChanged();
        return;
    }
    const QJsonObject& p = m_profiles.value(m_selectedProfileKey);
    QString id = p.value(QStringLiteral("ID")).toString();
    QString name = p.value(QStringLiteral("Name")).toString(id);
    QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();

    QVariantList rules;
    for (const auto& rv : readProfileCfg(cfg, QStringLiteral("filter/endpoints")).toArray()) {
        QString r = rv.toString();
        rules.append(QVariantMap{
            {QStringLiteral("raw"), r},
            {QStringLiteral("allow"), r.trimmed().startsWith('+')},
            {QStringLiteral("pattern"), r.trimmed().mid(1).trimmed()},
        });
    }

    QJsonValue vpnVal = readProfileCfg(cfg, QStringLiteral("spn/use"));
    QJsonValue stVal = readProfileCfg(cfg, QStringLiteral("splittun/use"));
    qint64 rx = 0, tx = 0;
    qint64 inetRx = 0, inetTx = 0;
    int alive = 0, blocked = 0;
    QVector<ChartSample> chartSamples;
    chartSamples.reserve(256);
    for (const auto& c : m_connections) {
        const QString& cp = c.profile;
        if (cp == id || cp.endsWith('/' + id) || (!name.isEmpty() && c.profileName.compare(name, Qt::CaseInsensitive) == 0)) {
            rx += c.rx;
            tx += c.tx;
            if (c.active) ++alive;
            const QString& vd = c.verdict;
            const bool isBlk = (vd == QLatin1String("block") || vd == QLatin1String("drop") || vd == QLatin1String("failed"));
            const bool isAcc = !c.internal && (vd == QLatin1String("accept") || vd == QLatin1String("reroute-spn") || vd == QLatin1String("reroute-splittun"));
            if (isBlk) ++blocked;
            const bool isInet = c.scope.contains(QLatin1String("internet"));
            if (isInet) { inetRx += c.rx; inetTx += c.tx; }
            if (isBlk) { ++m_selectedAppAllBlocked; if (isInet) ++m_selectedAppInetBlocked; }
            else if (isAcc) { ++m_selectedAppAllAllowed; if (isInet) ++m_selectedAppInetAllowed; }
            if ((isBlk || isAcc) && chartSamples.size() < 1500) {
                chartSamples.append({c.startedTs, isBlk, isInet, c.rx, c.tx});
            }
            if (m_selectedAppConns.size() < 1000) {
                m_selectedAppConns.append(QVariantMap{
                    {QStringLiteral("id"), c.id},
                    {QStringLiteral("domain"), c.domain.isEmpty() ? c.ip : c.domain},
                    {QStringLiteral("rawDomain"), c.domain},
                    {QStringLiteral("ip"), c.ip},
                    {QStringLiteral("port"), c.port},
                    {QStringLiteral("localIp"), c.localIp},
                    {QStringLiteral("localPort"), c.localPort},
                    {QStringLiteral("proto"), c.proto},
                    {QStringLiteral("direction"), c.direction},
                    {QStringLiteral("scope"), c.scope},
                    {QStringLiteral("country"), c.country},
                    {QStringLiteral("asOwner"), c.asOwner},
                    {QStringLiteral("asn"), c.asn},
                    {QStringLiteral("verdict"), vd},
                    {QStringLiteral("tunneled"), c.tunneled},
                    {QStringLiteral("active"), c.active},
                    {QStringLiteral("encrypted"), c.encrypted},
                    {QStringLiteral("reason"), c.reason},
                    {QStringLiteral("reasonOptionKey"), c.reasonOptionKey},
                    {QStringLiteral("filterLists"), c.filterLists},
                    {QStringLiteral("bytes"), c.bytesStr},
                    {QStringLiteral("rxStr"), c.rxStr.isEmpty() ? formatBytesStatic(c.rx) : c.rxStr},
                    {QStringLiteral("txStr"), c.txStr.isEmpty() ? formatBytesStatic(c.tx) : c.txStr},
                    {QStringLiteral("timeStr"), formatConnTime(c.startedTs)},
                    {QStringLiteral("fullTimeStr"), formatConnFullTime(c.startedTs)},
                    {QStringLiteral("endedTimeStr"), c.endedTs > 0 ? formatConnFullTime(c.endedTs) : QString()},
                });
            }
        }
    }

    m_selectedAppChartBins = buildChartBinsHelper(
        chartSamples, m_appChartInternetOnly, false, QDateTime::currentSecsSinceEpoch());

    int customSettingsCount = 0;
    for (auto it = m_settings.cbegin(); it != m_settings.cend(); ++it) {
        QVariantMap item = buildSettingMap(it.value(), &cfg);
        if (!item.value(QStringLiteral("settablePerApp")).toBool()) continue;
        if (item.value(QStringLiteral("modified")).toBool()) ++customSettingsCount;
        m_selectedAppSettings.append(item);
    }
    sortSettingsByOrder(m_selectedAppSettings);

    auto readScopeBool = [&](const QString& cfgKey, bool globalFallback, bool& overridden) -> bool {
        QJsonValue local = readProfileCfg(cfg, cfgKey);
        overridden = !local.isUndefined() && !local.isNull();
        return overridden ? jsonToBool(local, globalFallback) : globalFallback;
    };
    bool ovInternet = false, ovLan = false, ovP2p = false, ovInbound = false;
    bool appBlkInternet = readScopeBool(QStringLiteral("filter/blockInternet"), blockInternet(), ovInternet);
    bool appBlkLan = readScopeBool(QStringLiteral("filter/blockLAN"), blockLan(), ovLan);
    bool appBlkP2p = readScopeBool(QStringLiteral("filter/blockP2P"), blockP2p(), ovP2p);
    bool appBlkInbound = readScopeBool(QStringLiteral("filter/blockInbound"), blockInbound(), ovInbound);

    QString path = p.value(QStringLiteral("PresentationPath")).toString();
    if (path.isEmpty()) path = p.value(QStringLiteral("LinkedPath")).toString();
    if (path.isEmpty()) {
        for (const auto& v : p.value(QStringLiteral("Fingerprints")).toArray()) {
            const auto fp = v.toObject();
            if (fp.value(QStringLiteral("Type")).toString() == QLatin1String("path")) {
                path = fp.value(QStringLiteral("Value")).toString();
                if (!path.isEmpty()) break;
            }
        }
    }
    const bool hasIcon = hasCachedIcon(m_selectedProfileKey);
    if (!hasIcon) queueIconResolve(m_selectedProfileKey, true);
    const QString iconKey = QString::fromUtf8(QUrl::toPercentEncoding(m_selectedProfileKey));
    const QString avatarColor = appAvatarColor(id.isEmpty() ? name : id);

    m_selectedAppMap = QVariantMap{
        {QStringLiteral("key"), m_selectedProfileKey},
        {QStringLiteral("id"), id},
        {QStringLiteral("source"), p.value(QStringLiteral("Source")).toString()},
        {QStringLiteral("name"), name},
        {QStringLiteral("initials"), name.left(2).toUpper()},
        {QStringLiteral("hasIcon"), hasIcon},
        {QStringLiteral("iconKey"), iconKey},
        {QStringLiteral("avatarColor"), avatarColor},
        {QStringLiteral("path"), path},
        {QStringLiteral("action"), readProfileCfg(cfg, QStringLiteral("filter/defaultAction")).toString(effectiveValue(QStringLiteral("filter/defaultAction")).toString(QStringLiteral("permit")))},
        {QStringLiteral("actionOverridden"), !readProfileCfg(cfg, QStringLiteral("filter/defaultAction")).isUndefined()},
        {QStringLiteral("vpnMode"), vpnVal.isBool() ? (vpnVal.toBool() ? QStringLiteral("vpn") : QStringLiteral("direct")) : QStringLiteral("default")},
        {QStringLiteral("xrayNodeId"), readProfileCfg(cfg, QStringLiteral("spn/xrayNodeId")).toString().trimmed()},
        {QStringLiteral("xrayNodeName"), resolveXrayNodeName(m_xrayNodesList, readProfileCfg(cfg, QStringLiteral("spn/xrayNodeId")).toString().trimmed())},
        {QStringLiteral("splitMode"), stVal.isBool() ? (stVal.toBool() ? QStringLiteral("on") : QStringLiteral("off")) : QStringLiteral("default")},
        {QStringLiteral("zapretMode"), [&]() {
            const QString m = readProfileCfg(cfg, QStringLiteral("zapret/mode")).toString().trimmed().toLower();
            return (m == QLatin1String("enabled") || m == QLatin1String("disabled")) ? m : QStringLiteral("default");
        }()},
        {QStringLiteral("zapretProfileId"), readProfileCfg(cfg, QStringLiteral("zapret/profileId")).toString().trimmed()},
        {QStringLiteral("zapretProfileName"), resolveZapretProfileName(m_zapretProfilesList, readProfileCfg(cfg, QStringLiteral("zapret/profileId")).toString().trimmed())},
        {QStringLiteral("zapretCustomArgs"), readProfileCfg(cfg, QStringLiteral("zapret/customArgs")).toString().trimmed()},
        {QStringLiteral("blockInternet"), appBlkInternet},
        {QStringLiteral("blockLan"), appBlkLan},
        {QStringLiteral("blockP2p"), appBlkP2p},
        {QStringLiteral("blockInbound"), appBlkInbound},
        {QStringLiteral("overriddenInternet"), ovInternet},
        {QStringLiteral("overriddenLan"), ovLan},
        {QStringLiteral("overriddenP2p"), ovP2p},
        {QStringLiteral("overriddenInbound"), ovInbound},
        {QStringLiteral("customCount"), customSettingsCount},
        {QStringLiteral("rules"), rules},
        {QStringLiteral("alive"), alive},
        {QStringLiteral("blocked"), blocked},
        {QStringLiteral("rxStr"), formatBytes(rx)},
        {QStringLiteral("txStr"), formatBytes(tx)},
        {QStringLiteral("rxInetStr"), formatBytes(inetRx)},
        {QStringLiteral("txInetStr"), formatBytes(inetTx)},
        {QStringLiteral("fpCount"), p.value(QStringLiteral("Fingerprints")).toArray().size()},
    };
    emit selectedAppChanged();
}

void PortmasterBackend::rebuildConnectionsCache() {
    if (!m_uiWindowVisible) {
        m_connsDirty = true;
        return;
    }
    m_connsDirty = false;
    const int limit = qMin(qMax(500, m_historyLimit), static_cast<int>(m_connections.size()));

    int allowedTotal = 0;
    int blockedTotal = 0;
    int inetAllowedTotal = 0;
    int inetBlockedTotal = 0;
    int internetBlockedTotal = 0;
    int activeTotal = 0;
    int tunneledTotal = 0;
    qint64 totalRx = 0;
    qint64 totalTx = 0;
    qint64 inetRx = 0;
    qint64 inetTx = 0;

    const qint64 nowSec = QDateTime::currentSecsSinceEpoch();
    QVector<ChartSample> chartSamples;
    chartSamples.reserve(qMin(static_cast<int>(m_connections.size()), 1500));

    QHash<QString, int> countryCounts;
    QHash<QString, int> blockedAppCounts;
    QHash<QString, QString> blockedAppNames;

    for (size_t i = 0; i < m_connections.size(); ++i) {
        const ConnRecord& c = m_connections[i];
        const QString& vd = c.verdict;
        const bool isBlk = (vd == QLatin1String("block") || vd == QLatin1String("drop") || vd == QLatin1String("failed"));
        const bool isAcc = !c.internal && (vd == QLatin1String("accept") || vd == QLatin1String("reroute-spn") || vd == QLatin1String("reroute-splittun"));
        const bool isInet = c.scope.contains(QLatin1String("internet"));
        const bool isActive = c.active;
        const bool isTun = c.tunneled;
        const qint64 rx = c.rx;
        const qint64 tx = c.tx;
        const QString& cc = c.country;
        const QString& profKey = c.profileKey;
        const QString& profName = c.profileName;

        if (isBlk) {
            ++blockedTotal;
            if (isInet) {
                ++internetBlockedTotal;
                ++inetBlockedTotal;
            }
            if (!profKey.isEmpty()) {
                blockedAppCounts[profKey] += 1;
                if (!profName.isEmpty()) blockedAppNames[profKey] = profName;
            }
        } else if (isAcc) {
            ++allowedTotal;
            if (isInet) ++inetAllowedTotal;
        }
        if (isActive) ++activeTotal;
        if (isTun) ++tunneledTotal;
        totalRx += rx;
        totalTx += tx;
        if (isInet) {
            inetRx += rx;
            inetTx += tx;
        }

        if (isAcc && !cc.isEmpty() && cc != QLatin1String("-99") && (!m_dashboardMapActiveOnly || isActive)) {
            countryCounts[cc] += 1;
        }

        if ((isBlk || isAcc) && chartSamples.size() < 5000) {
            const qint64 baseRx = qMax<qint64>(0, rx - c.accountedLiveRx);
            const qint64 baseTx = qMax<qint64>(0, tx - c.accountedLiveTx);
            chartSamples.append({c.startedTs, isBlk, isInet, baseRx, baseTx});
        }
    }

    m_connAllowedTotal = allowedTotal;
    m_connBlockedTotal = blockedTotal;
    m_connInetAllowedTotal = inetAllowedTotal;
    m_connInetBlockedTotal = inetBlockedTotal;
    m_connInternetBlockedTotal = internetBlockedTotal;
    m_connActiveTotal = activeTotal;
    m_connTunneledTotal = tunneledTotal;
    m_connRxStr = formatBytes(totalRx);
    m_connTxStr = formatBytes(totalTx);
    m_connInetRxStr = formatBytes(inetRx);
    m_connInetTxStr = formatBytes(inetTx);

    const auto& liveBw = m_dashboardChartInternetOnly ? m_liveInetBwBins : m_liveBwBins;
    m_connChartBins = buildChartBinsHelper(chartSamples, m_dashboardChartInternetOnly, true, nowSec, &liveBw);

    QVector<QPair<QString, int>> cList;
    cList.reserve(countryCounts.size());
    for (auto it = countryCounts.cbegin(); it != countryCounts.cend(); ++it) {
        cList.append({it.key(), it.value()});
    }
    std::sort(cList.begin(), cList.end(), [](const auto& a, const auto& b) {
        if (a.second != b.second) return a.second > b.second;
        return a.first < b.first;
    });
    m_connCountriesSummary.clear();
    for (int i = 0; i < cList.size() && i < 24; ++i) {
        const QString& cc = cList[i].first;
        m_connCountriesSummary.append(QVariantMap{
            {QStringLiteral("code"), cc},
            {QStringLiteral("name"), countryName(cc)},
            {QStringLiteral("count"), cList[i].second},
        });
    }

    QVector<QPair<QString, int>> bList;
    bList.reserve(blockedAppCounts.size());
    for (auto it = blockedAppCounts.cbegin(); it != blockedAppCounts.cend(); ++it) {
        bList.append({it.key(), it.value()});
    }
    std::sort(bList.begin(), bList.end(), [](const auto& a, const auto& b) {
        if (a.second != b.second) return a.second > b.second;
        return a.first < b.first;
    });
    m_blockedAppsSummary.clear();
    for (int i = 0; i < bList.size() && i < 18; ++i) {
        const QString& pk = bList[i].first;
        QString nm = blockedAppNames.value(pk);
        if (m_profiles.contains(pk)) {
            const auto& p = m_profiles.value(pk);
            const QString pn = p.value(QStringLiteral("Name")).toString();
            if (!pn.isEmpty()) nm = pn;
        }
        if (nm.isEmpty()) nm = pk.section('/', -1);
        m_blockedAppsSummary.append(QVariantMap{
            {QStringLiteral("profileKey"), pk},
            {QStringLiteral("name"), nm},
            {QStringLiteral("initials"), nm.left(2).toUpper()},
            {QStringLiteral("hasIcon"), hasCachedIcon(pk)},
            {QStringLiteral("iconKey"), QString::fromUtf8(QUrl::toPercentEncoding(pk))},
            {QStringLiteral("avatarColor"), appAvatarColor(nm)},
            {QStringLiteral("count"), bList[i].second},
        });
    }

    const qint64 nowMs = QDateTime::currentMSecsSinceEpoch();
    if (m_lastSpeedMs > 0 && nowMs > m_lastSpeedMs) {
        const double dtSec = static_cast<double>(nowMs - m_lastSpeedMs) / 1000.0;
        const qint64 dRx = qMax<qint64>(0, totalRx - m_lastSpeedRxTotal);
        const qint64 dTx = qMax<qint64>(0, totalTx - m_lastSpeedTxTotal);
        m_liveRxSpeedStr = formatBytes(static_cast<qint64>(dRx / dtSec)) + QStringLiteral("/s");
        m_liveTxSpeedStr = formatBytes(static_cast<qint64>(dTx / dtSec)) + QStringLiteral("/s");
    }
    m_lastSpeedRxTotal = totalRx;
    m_lastSpeedTxTotal = totalTx;
    m_lastSpeedMs = nowMs;

    m_connModel->syncFrom(limit);
    emit connectionsChanged();
}

void PortmasterBackend::rebuildChartBinsOnly() {
    if (!m_uiWindowVisible || m_demoMode) return;
    const qint64 nowSec = QDateTime::currentSecsSinceEpoch();
    QVector<ChartSample> chartSamples;
    chartSamples.reserve(qMin(static_cast<int>(m_connections.size()), 5000));
    for (const auto& c : m_connections) {
        if (chartSamples.size() >= 5000) break;
        const QString& vd = c.verdict;
        const bool isBlk = (vd == QLatin1String("block") || vd == QLatin1String("drop") || vd == QLatin1String("failed"));
        const bool isInet = c.scope.contains(QLatin1String("internet"));
        const qint64 baseRx = qMax<qint64>(0, c.rx - c.accountedLiveRx);
        const qint64 baseTx = qMax<qint64>(0, c.tx - c.accountedLiveTx);
        chartSamples.append({c.startedTs, isBlk, isInet, baseRx, baseTx});
    }
    const auto& liveBw = m_dashboardChartInternetOnly ? m_liveInetBwBins : m_liveBwBins;
    m_connChartBins = buildChartBinsHelper(chartSamples, m_dashboardChartInternetOnly, true, nowSec, &liveBw);
    emit connectionsChanged();
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
}

QVariantMap PortmasterBackend::buildSettingMap(const QJsonObject& s, const QJsonObject* appCfg) const {
    const QString key = s.value(QStringLiteral("Key")).toString();
    const int optType = s.value(QStringLiteral("OptType")).toInt(1);
    const QJsonObject ann = s.value(QStringLiteral("Annotations")).toObject();
    const int order = ann.value(QStringLiteral("safing/portbase:ui:order")).toInt(9999);
    const QString category = ann.value(QStringLiteral("safing/portbase:ui:category")).toString();
    const bool settablePerApp = ann.value(QStringLiteral("safing/portmaster:settable-per-app")).toBool(false)
        || key == QLatin1String("dns/nameservers");

    QVariantList choices;
    for (const auto& pv : s.value(QStringLiteral("PossibleValues")).toArray()) {
        QVariantMap cm = pv.toObject().toVariantMap();
        const QString rawVal = cm.value(QStringLiteral("Value")).toString();
        const QString rawName = cm.value(QStringLiteral("Name")).toString();
        cm.insert(QStringLiteral("Name"), localizeChoiceName(rawName, rawVal, m_ru));
        choices.append(cm);
    }

    const auto& dict = m_ru ? m_i18nRu : m_i18nEn;
    const QString locName = dict.value(QStringLiteral("cfg.%1.name").arg(key), s.value(QStringLiteral("Name")).toString());
    const QString locDesc = dict.value(QStringLiteral("cfg.%1.desc").arg(key), s.value(QStringLiteral("Description")).toString());

    const QJsonValue globalEff = effectiveCfgVal(s);
    QJsonValue eff = globalEff;
    bool modified = s.contains(QLatin1String("Value")) && !s.value(QLatin1String("Value")).isNull();

    if (appCfg != nullptr) {
        const QJsonValue localVal = readProfileCfg(*appCfg, key);
        modified = !localVal.isUndefined() && !localVal.isNull();
        if (modified) eff = localVal;
    }

    QString strVal;
    QStringList arrayItems;
    if (eff.isBool()) strVal = eff.toBool() ? QStringLiteral("true") : QStringLiteral("false");
    else if (eff.isDouble()) strVal = QString::number(static_cast<qint64>(eff.toDouble()));
    else if (eff.isString()) strVal = eff.toString();
    else if (eff.isArray()) {
        for (const auto& a : eff.toArray()) arrayItems << a.toString();
        strVal = arrayItems.join(QStringLiteral(", "));
    }

    return QVariantMap{
        {QStringLiteral("key"), key},
        {QStringLiteral("subsystem"), key.section('/', 0, 0)},
        {QStringLiteral("category"), category},
        {QStringLiteral("order"), order},
        {QStringLiteral("settablePerApp"), settablePerApp},
        {QStringLiteral("name"), locName},
        {QStringLiteral("description"), locDesc},
        {QStringLiteral("optType"), optType},
        {QStringLiteral("expertise"), s.value(QStringLiteral("ExpertiseLevel")).toInt(0)},
        {QStringLiteral("modified"), modified},
        {QStringLiteral("valueStr"), strVal},
        {QStringLiteral("boolVal"), jsonToBool(eff)},
        {QStringLiteral("intVal"), static_cast<int>(eff.toDouble(0))},
        {QStringLiteral("arrayItems"), arrayItems},
        {QStringLiteral("choices"), choices},
        {QStringLiteral("globalDisplay"), formatSettingDisplay(globalEff, optType, choices, m_ru)},
    };
}

void PortmasterBackend::rebuildSettingsCache() {
    m_settingsCache.clear();
    for (auto it = m_settings.cbegin(); it != m_settings.cend(); ++it) {
        if (it.key() == QLatin1String("core/releaseLevel") || it.key() == QLatin1String("core/metrics/comment")) {
            continue;
        }
        m_settingsCache.append(buildSettingMap(it.value(), nullptr));
    }
    sortSettingsByOrder(m_settingsCache);
    emit settingsChanged();
    updateTrayMenu();
}

void PortmasterBackend::rebuildNotificationsCache() {
    m_alertsCache.clear();
    m_promptsCache.clear();
    m_paused = false;
    m_vpnPaused = false;
    m_pauseUntil.clear();

    for (auto it = m_notifications.cbegin(); it != m_notifications.cend(); ++it) {
        const auto& n = it.value();
        QString id = n.value(QStringLiteral("EventID")).toString();
        int nType = n.value(QStringLiteral("Type")).toInt(0);
        if (id == QLatin1String("control:paused")) {
            QJsonObject data = n.value(QStringLiteral("EventData")).toObject();
            m_paused = true;
            m_vpnPaused = data.value(QStringLiteral("SPN")).toBool() && !data.value(QStringLiteral("Interception")).toBool();
            m_pauseUntil = data.value(QStringLiteral("TillTime")).toString();
            continue;
        }
        QVariantMap item{
            {QStringLiteral("id"), id},
            {QStringLiteral("title"), n.value(QStringLiteral("Title")).toString()},
            {QStringLiteral("message"), n.value(QStringLiteral("Message")).toString()},
            {QStringLiteral("type"), nType},
        };
        if (nType == 100) m_promptsCache.append(item);
        else m_alertsCache.append(item);
    }
    emit notificationsChanged();
    updateTrayIcon();
}

void PortmasterBackend::setAppAction(const QString& scopedKey, const QString& action) {
    setAppSetting(scopedKey, QStringLiteral("filter/defaultAction"), action);
}

void PortmasterBackend::setAppVpnMode(const QString& scopedKey, const QString& mode) {
    if (mode == QLatin1String("vpn")) setAppSetting(scopedKey, QStringLiteral("spn/use"), true);
    else if (mode == QLatin1String("direct")) setAppSetting(scopedKey, QStringLiteral("spn/use"), false);
    else resetAppSetting(scopedKey, QStringLiteral("spn/use"));
}

void PortmasterBackend::setAppXrayNode(const QString& scopedKey, const QString& nodeId) {
    const QString trimmed = nodeId.trimmed();
    if (trimmed.isEmpty()) resetAppSetting(scopedKey, QStringLiteral("spn/xrayNodeId"));
    else setAppSetting(scopedKey, QStringLiteral("spn/xrayNodeId"), trimmed);
}

void PortmasterBackend::setAppSplitMode(const QString& scopedKey, const QString& mode) {
    if (mode == QLatin1String("on")) setAppSetting(scopedKey, QStringLiteral("splittun/use"), true);
    else if (mode == QLatin1String("off")) setAppSetting(scopedKey, QStringLiteral("splittun/use"), false);
    else resetAppSetting(scopedKey, QStringLiteral("splittun/use"));
}

void PortmasterBackend::setAppZapretMode(const QString& scopedKey, const QString& mode) {
    const QString m = mode.trimmed().toLower();
    if (m == QLatin1String("enabled") || m == QLatin1String("disabled")) {
        setAppSetting(scopedKey, QStringLiteral("zapret/mode"), m);
    } else {
        resetAppSetting(scopedKey, QStringLiteral("zapret/mode"));
    }
}

void PortmasterBackend::assignTestedStrategy(const QString& scopedKey, const QString& profileId, const QString& flavor) {
    if (profileId.isEmpty() || !m_profiles.contains(scopedKey) || m_demoMode) return;
    const QJsonObject request{
        {QStringLiteral("id"), profileId},
        {QStringLiteral("flavor"), flavor},
        {QStringLiteral("saveForApp"), true},
        {QStringLiteral("apply"), false},
    };
    m_api->httpPost(QStringLiteral("/api/v1/zapret/select-profile"),
        QJsonDocument(request).toJson(QJsonDocument::Compact), QStringLiteral("application/json"),
        [this, scopedKey, profileId](int code, const QByteArray& response, const QString& error) {
            if (code != 200 || QJsonDocument::fromJson(response).object().value(QStringLiteral("id")).toString() != profileId) {
                emit toastMessage(QStringLiteral("Zapret"), error.isEmpty() ? QString::fromUtf8(response) : error, true);
                return;
            }
            if (!m_profiles.contains(scopedKey)) return;
            auto app = m_profiles.value(scopedKey);
            auto cfg = app.value(QStringLiteral("Config")).toObject();
            // Submit one profile update. Old custom arguments would replace the tested strategy.
            writeProfileCfg(cfg, QStringLiteral("zapret/mode"), QStringLiteral("enabled"));
            writeProfileCfg(cfg, QStringLiteral("zapret/customArgs"), QJsonValue::Undefined);
            writeProfileCfg(cfg, QStringLiteral("zapret/profileId"), profileId);
            app.insert(QStringLiteral("Config"), cfg);
            m_profiles.insert(scopedKey, app);
            m_api->sendPutFrame(QStringLiteral("update"), scopedKey, app);
            rebuildAppsCache();
            if (scopedKey == m_selectedProfileKey) rebuildSelectedAppCache();
            refreshHttpData();
        });
}

void PortmasterBackend::assignAppZapret(const QString& scopedKey, const QString& profileId, const QString& flavor) {
    Q_UNUSED(flavor);
    const QString trimmed = profileId.trimmed();
    if (!m_profiles.contains(scopedKey) || trimmed.isEmpty()) return;
    auto app = m_profiles.value(scopedKey);
    auto cfg = app.value(QStringLiteral("Config")).toObject();
    writeProfileCfg(cfg, QStringLiteral("zapret/mode"), QStringLiteral("enabled"));
    writeProfileCfg(cfg, QStringLiteral("zapret/customArgs"), QJsonValue::Undefined);
    writeProfileCfg(cfg, QStringLiteral("zapret/profileId"), trimmed);
    app.insert(QStringLiteral("Config"), cfg);
    m_profiles.insert(scopedKey, app);
    if (!m_demoMode) {
        m_api->sendPutFrame(QStringLiteral("update"), scopedKey, app);
    }
    rebuildAppsCache();
    if (scopedKey == m_selectedProfileKey) rebuildSelectedAppCache();
    if (!m_demoMode) {
        QTimer::singleShot(300, this, &PortmasterBackend::refreshHttpData);
    }
    emit toastMessage(QStringLiteral("Zapret"),
        m_ru ? QStringLiteral("Обход для приложения назначен.") : QStringLiteral("Per-app bypass assigned."),
        false);
}

void PortmasterBackend::setAppZapretProfile(const QString& scopedKey, const QString& profileId) {
    const QString trimmed = profileId.trimmed();
    if (trimmed.isEmpty()) resetAppSetting(scopedKey, QStringLiteral("zapret/profileId"));
    else {
        const auto flavor = m_zapretStatusMap.value(QStringLiteral("flavor")).toString();
        const bool isLinux = (QSysInfo::kernelType() == QLatin1String("linux"));
        for (const auto& item : std::as_const(m_zapretProfilesList)) {
            const auto profile = item.toMap();
            const auto engine = profile.value(QStringLiteral("flavor")).toString();
            if (profile.value(QStringLiteral("id")).toString() == trimmed &&
                (isLinux || engine == flavor || engine == QLatin1String("native") || engine == QLatin1String("byedpi")
                 || (flavor == QLatin1String("zapret2") && engine == QLatin1String("flowseal")))) {
                setAppSetting(scopedKey, QStringLiteral("zapret/profileId"), trimmed);
                return;
            }
        }
        emit toastMessage(QStringLiteral("Zapret"), m_ru
            ? QStringLiteral("Стратегия недоступна для выбранного движка.")
            : QStringLiteral("Strategy unavailable for the selected engine."), true);
    }
}

void PortmasterBackend::setAppZapretCustomArgs(const QString& scopedKey, const QString& customArgs) {
    const QString trimmed = customArgs.trimmed();
    if (trimmed.isEmpty()) resetAppSetting(scopedKey, QStringLiteral("zapret/customArgs"));
    else setAppSetting(scopedKey, QStringLiteral("zapret/customArgs"), trimmed);
}

void PortmasterBackend::setAppBlockLan(const QString& scopedKey, bool blocked) {
    setAppSetting(scopedKey, QStringLiteral("filter/blockLAN"), blocked);
}

void PortmasterBackend::setAppSetting(const QString& scopedKey, const QString& cfgKey, const QVariant& val) {
    if (!m_profiles.contains(scopedKey) || cfgKey.isEmpty()) return;
    QJsonObject p = m_profiles.value(scopedKey);
    QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();
    writeProfileCfg(cfg, cfgKey, variantToJsonValue(val));
    p.insert(QStringLiteral("Config"), cfg);
    m_profiles.insert(scopedKey, p);
    if (!m_demoMode) m_api->sendPutFrame(QStringLiteral("update"), scopedKey, p);
    rebuildAppsCache();
    if (scopedKey == m_selectedProfileKey) rebuildSelectedAppCache();
}

void PortmasterBackend::resetAppSetting(const QString& scopedKey, const QString& cfgKey) {
    if (!m_profiles.contains(scopedKey) || cfgKey.isEmpty()) return;
    QJsonObject p = m_profiles.value(scopedKey);
    QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();
    writeProfileCfg(cfg, cfgKey, QJsonValue::Undefined);
    p.insert(QStringLiteral("Config"), cfg);
    m_profiles.insert(scopedKey, p);
    if (!m_demoMode) m_api->sendPutFrame(QStringLiteral("update"), scopedKey, p);
    rebuildAppsCache();
    if (scopedKey == m_selectedProfileKey) rebuildSelectedAppCache();
}

void PortmasterBackend::applyAppPreset(const QString& scopedKey, const QString& cfgKey, const QStringList& values, bool append) {
    if (!m_profiles.contains(scopedKey) || cfgKey.isEmpty()) return;
    const QJsonObject cfg = m_profiles.value(scopedKey).value(QStringLiteral("Config")).toObject();
    QJsonValue baseVal = readProfileCfg(cfg, cfgKey);
    if (baseVal.isUndefined() || baseVal.isNull()) baseVal = effectiveValue(cfgKey);
    setAppSetting(scopedKey, cfgKey, mergePresetValues(baseVal.toArray(), values, append));
}

void PortmasterBackend::addAppRule(const QString& scopedKey, const QString& rule) {
    const QString trimmed = rule.trimmed();
    if (!m_profiles.contains(scopedKey) || trimmed.isEmpty()) return;
    QJsonObject p = m_profiles.value(scopedKey);
    QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();
    QJsonArray arr = readProfileCfg(cfg, QStringLiteral("filter/endpoints")).toArray();

    QJsonArray next;
    next.append(trimmed);

    QStringList dropList{trimmed};
    if (trimmed.startsWith(QLatin1String("+ ")) || trimmed.startsWith(QLatin1String("- "))) {
        const QString sign = trimmed.left(1);
        const QString oppSign = (sign == QLatin1String("+")) ? QStringLiteral("-") : QStringLiteral("+");
        const QString target = trimmed.mid(2).trimmed();
        if (!target.isEmpty()) {
            dropList.append(oppSign + QStringLiteral(" ") + target);
            const QString bare = target.startsWith('.') ? target.mid(1) : QString();
            const QString dotted = target.startsWith('.') ? QString() : (QStringLiteral(".") + target);
            if (!bare.isEmpty()) {
                dropList.append(sign + QStringLiteral(" ") + bare);
                dropList.append(oppSign + QStringLiteral(" ") + bare);
            }
            if (!dotted.isEmpty()) {
                dropList.append(sign + QStringLiteral(" ") + dotted);
                dropList.append(oppSign + QStringLiteral(" ") + dotted);
            }
        }
    }

    for (const auto& v : arr) {
        const QString cur = v.toString().trimmed();
        if (!cur.isEmpty() && !dropList.contains(cur)) {
            next.append(cur);
        }
    }
    setAppSetting(scopedKey, QStringLiteral("filter/endpoints"), next.toVariantList());
}

void PortmasterBackend::removeAppRule(const QString& scopedKey, const QString& rule) {
    if (!m_profiles.contains(scopedKey)) return;
    QJsonObject p = m_profiles.value(scopedKey);
    QJsonObject cfg = p.value(QStringLiteral("Config")).toObject();
    QJsonArray arr = readProfileCfg(cfg, QStringLiteral("filter/endpoints")).toArray();
    QJsonArray next;
    for (const auto& v : arr) {
        if (v.toString() != rule) next.append(v);
    }
    setAppSetting(scopedKey, QStringLiteral("filter/endpoints"), next.toVariantList());
}

void PortmasterBackend::promoteRuleToGlobal(const QString& cfgKey, const QString& rule) {
    applyPreset(cfgKey, {rule}, true);
}

static bool globMatchQt(const QString& pattern, const QString& text) {
    int pi = 0, ti = 0;
    int starPi = -1, matchTi = 0;
    while (ti < text.size()) {
        if (pi < pattern.size() && (pattern[pi] == QLatin1Char('?') || pattern[pi] == text[ti])) {
            ++pi;
            ++ti;
        } else if (pi < pattern.size() && pattern[pi] == QLatin1Char('*')) {
            starPi = pi++;
            matchTi = ti;
        } else if (starPi >= 0) {
            pi = starPi + 1;
            ti = ++matchTi;
        } else {
            return false;
        }
    }
    while (pi < pattern.size() && pattern[pi] == QLatin1Char('*')) ++pi;
    return pi == pattern.size();
}

QString PortmasterBackend::testAppPath(const QString& scopedKey, const QString& testPath) const {
    if (!m_profiles.contains(scopedKey)) return {};
    const QString input = testPath.trimmed().replace('\\', '/').toLower();
    if (input.isEmpty()) return {};
    const auto p = m_profiles.value(scopedKey);
    const QString linked = p.value(QStringLiteral("LinkedPath")).toString().replace('\\', '/').toLower();
    const QString pres = p.value(QStringLiteral("PresentationPath")).toString().replace('\\', '/').toLower();
    if (linked == input || pres == input) {
        return QStringLiteral("MATCH (Exact LinkedPath)");
    }
    if ((!linked.isEmpty() && (linked.contains('*') || linked.contains('?')) && globMatchQt(linked, input)) ||
        (!pres.isEmpty() && (pres.contains('*') || pres.contains('?')) && globMatchQt(pres, input))) {
        return QStringLiteral("MATCH (Wildcard LinkedPath)");
    }
    for (const auto& v : p.value(QStringLiteral("Fingerprints")).toArray()) {
        const auto fp = v.toObject();
        if (fp.value(QStringLiteral("Type")).toString() == QLatin1String("path")) {
            QString val = fp.value(QStringLiteral("Value")).toString().replace('\\', '/').toLower();
            QString op = fp.value(QStringLiteral("Operation")).toString();
            bool isGlob = (op == QLatin1String("glob")) || val.contains('*') || val.contains('?');
            bool hit = (op == QLatin1String("prefix")) ? input.startsWith(val)
                     : (op == QLatin1String("regex")) ? QRegularExpression(val).match(input).hasMatch()
                     : isGlob ? globMatchQt(val, input)
                     : (input == val);
            if (hit) {
                return QStringLiteral("MATCH (%1%2)")
                    .arg(isGlob ? QStringLiteral("Wildcard: ") : QString())
                    .arg(fp.value(QStringLiteral("Value")).toString());
            }
        }
    }
    return QStringLiteral("NO MATCH");
}

void PortmasterBackend::updateAppPathPattern(const QString& scopedKey, const QString& newPath, bool asWildcard) {
    if (!m_profiles.contains(scopedKey)) return;
    const QString trimmed = newPath.trimmed();
    if (trimmed.isEmpty()) return;
    const bool useGlob = asWildcard || trimmed.contains('*') || trimmed.contains('?');
    QJsonObject p = m_profiles.value(scopedKey);
    p.insert(QStringLiteral("LinkedPath"), trimmed);
    p.insert(QStringLiteral("PresentationPath"), trimmed);
    p.insert(QStringLiteral("UsePresentationPath"), true);

    QJsonArray fps = p.value(QStringLiteral("Fingerprints")).toArray();
    QJsonArray nextFps;
    bool updatedPathFp = false;
    const QString op = useGlob ? QStringLiteral("glob") : QStringLiteral("equals");
    for (const auto& v : fps) {
        QJsonObject fp = v.toObject();
        if (fp.value(QStringLiteral("Type")).toString() == QLatin1String("path")) {
            if (!updatedPathFp) {
                fp.insert(QStringLiteral("Operation"), op);
                fp.insert(QStringLiteral("Value"), trimmed);
                nextFps.append(fp);
                updatedPathFp = true;
            }
        } else {
            nextFps.append(fp);
        }
    }
    if (!updatedPathFp) {
        nextFps.append(QJsonObject{
            {QStringLiteral("Type"), QStringLiteral("path")},
            {QStringLiteral("Key"), QString()},
            {QStringLiteral("Operation"), op},
            {QStringLiteral("Value"), trimmed},
            {QStringLiteral("MergedFrom"), QString()},
        });
    }
    p.insert(QStringLiteral("Fingerprints"), nextFps);
    m_profiles.insert(scopedKey, p);
    if (!m_demoMode) m_api->sendPutFrame(QStringLiteral("update"), scopedKey, p);
    rebuildAppsCache();
    if (scopedKey == m_selectedProfileKey) rebuildSelectedAppCache();
    emit toastMessage(
        m_ru ? QStringLiteral("Путь профиля") : QStringLiteral("Profile Path"),
        m_ru ? (useGlob ? QStringLiteral("Маска пути (*) сохранена.") : QStringLiteral("Путь бинарника сохранён."))
             : (useGlob ? QStringLiteral("Wildcard path pattern (*) saved.") : QStringLiteral("Binary path saved.")),
        false);
}

void PortmasterBackend::createProfile(const QString& name, const QString& path, const QString& description) {
    QString trimmedName = name.trimmed();
    QString trimmedPath = path.trimmed();
    if (trimmedName.isEmpty()) return;
    QString slug = trimmedName.toLower().replace(QRegularExpression(QStringLiteral("[^a-z0-9]+")), QStringLiteral("-"));
    QString id = QStringLiteral("%1-%2").arg(slug).arg(QDateTime::currentSecsSinceEpoch() % 10000);
    const QString fpOp = (trimmedPath.contains('*') || trimmedPath.contains('?'))
        ? QStringLiteral("glob")
        : QStringLiteral("equals");
    QJsonObject fp{{QStringLiteral("Type"), QStringLiteral("path")}, {QStringLiteral("Operation"), fpOp}, {QStringLiteral("Value"), trimmedPath}};
    QJsonObject p{
        {QStringLiteral("ID"), id},
        {QStringLiteral("Source"), QStringLiteral("local")},
        {QStringLiteral("Name"), trimmedName},
        {QStringLiteral("Description"), description.trimmed()},
        {QStringLiteral("LinkedPath"), trimmedPath},
        {QStringLiteral("PresentationPath"), trimmedPath},
        {QStringLiteral("Fingerprints"), trimmedPath.isEmpty() ? QJsonArray{} : QJsonArray{fp}},
    };
    QString key = QStringLiteral("core:profiles/local/%1").arg(id);
    m_api->sendPutFrame(QStringLiteral("create"), key, p);
}

void PortmasterBackend::deleteProfile(const QString& scopedKey) {
    m_api->sendDeleteFrame(scopedKey);
    m_profiles.remove(scopedKey);
    if (m_selectedProfileKey == scopedKey) {
        m_selectedProfileKey.clear();
        rebuildSelectedAppCache();
    }
    rebuildAppsCache();
}

void PortmasterBackend::exportProfile(const QString& scopedKey) {
    QString clean = scopedKey;
    clean.remove(QStringLiteral("core:profiles/"));
    if (m_demoMode) {
        const QJsonObject p = m_profiles.value(scopedKey);
        m_modalTitle = QStringLiteral("Export Profile: ") + clean;
        m_modalBody = QString::fromUtf8(QJsonDocument(p).toJson(QJsonDocument::Indented));
        emit modalChanged();
        return;
    }
    m_api->httpGet(QStringLiteral("/api/v1/sync/profile/export?id=") + QString::fromUtf8(QUrl::toPercentEncoding(clean)),
        [this, clean](int code, const QByteArray& body, const QString&) {
            if (code == 200) {
                m_modalTitle = QStringLiteral("Export Profile: ") + clean;
                m_modalBody = QString::fromUtf8(body);
                emit modalChanged();
            }
        });
}

void PortmasterBackend::exportProfiles(const QStringList& scopedKeys) {
    QStringList targets = scopedKeys;
    if (targets.isEmpty()) {
        for (const QVariant& av : m_allAppsCache) {
            const QVariantMap m = av.toMap();
            if (!m.value(QStringLiteral("internal")).toBool()) {
                targets.append(m.value(QStringLiteral("key")).toString());
            }
        }
    }
    if (targets.size() == 1) {
        exportProfile(targets.first());
        return;
    }
    QJsonArray arr;
    for (const QString& k : targets) {
        if (m_profiles.contains(k)) {
            arr.append(m_profiles.value(k));
        }
    }
    m_modalTitle = m_ru ? QStringLiteral("Экспорт профилей (%1)").arg(arr.size())
                        : QStringLiteral("Export Profiles (%1)").arg(arr.size());
    m_modalBody = QString::fromUtf8(QJsonDocument(arr).toJson(QJsonDocument::Indented));
    emit modalChanged();
}

void PortmasterBackend::mergeProfiles(const QString& newName, const QString& primaryKey, const QStringList& secondaryKeys) {
    auto cleanId = [](QString k) {
        k.remove(QStringLiteral("core:profiles/"));
        return k;
    };
    const QString primary = cleanId(primaryKey);
    QJsonArray fromArr;
    for (const QString& s : secondaryKeys) {
        const QString cs = cleanId(s);
        if (!cs.isEmpty() && cs != primary) fromArr.append(cs);
    }
    if (primary.isEmpty() || fromArr.isEmpty()) return;

    QJsonObject payload{
        {QStringLiteral("name"), newName.trimmed()},
        {QStringLiteral("to"), primary},
        {QStringLiteral("from"), fromArr},
    };
    m_api->httpPost(QStringLiteral("/api/v1/profile/merge"), QJsonDocument(payload).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this](int code, const QByteArray& body, const QString& err) {
            if (code >= 200 && code < 300) {
                emit toastMessage(
                    m_ru ? QStringLiteral("Профили объединены") : QStringLiteral("Profiles Merged"),
                    m_ru ? QStringLiteral("Выбранные профили объединены.") : QStringLiteral("Selected profiles have been merged."),
                    false);
                scheduleAppsRebuild();
            } else {
                emit toastMessage(
                    m_ru ? QStringLiteral("Ошибка объединения") : QStringLiteral("Merge Failed"),
                    err.isEmpty() ? QString::fromUtf8(body) : err,
                    true);
            }
        });
}

void PortmasterBackend::importProfile(const QString& rawPayload) {
    m_api->httpPost(QStringLiteral("/api/v1/sync/profile/import?allowReplace=true"), rawPayload.toUtf8(), QStringLiteral("text/plain"), nullptr);
}

void PortmasterBackend::copyToClipboard(const QString& text) {
    const QString trimmed = text.trimmed();
    if (trimmed.isEmpty()) return;
    if (QClipboard* cb = QGuiApplication::clipboard()) {
        cb->setText(trimmed);
        emit toastMessage(
            m_ru ? QStringLiteral("Скопировано") : QStringLiteral("Copied"),
            trimmed,
            false);
    }
}

QVariantList PortmasterBackend::availableThemes() const {
    QVariantList out;
    for (const auto& spec : kQtThemes) {
        out.append(QVariantMap{
            {QStringLiteral("id"), QLatin1String(spec.id)},
            {QStringLiteral("label"), QLatin1String(spec.label)},
            {QStringLiteral("isLight"), spec.isLight},
            {QStringLiteral("bg"), QLatin1String(spec.bg)},
            {QStringLiteral("accent"), QLatin1String(spec.accent)},
        });
    }
    return out;
}

void PortmasterBackend::setThemeId(const QString& id) {
    QString resolved;
    QVariantMap next = buildThemeMap(id, &resolved);
    if (m_themeId == resolved && !m_themeMap.isEmpty()) return;
    m_themeId = resolved;
    m_themeMap = std::move(next);
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("themeId"), m_themeId);
    emit themeChanged();
}

void PortmasterBackend::setHideGraphs(bool v) {
    if (m_hideGraphs == v) return;
    m_hideGraphs = v;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("hideGraphs"), m_hideGraphs);
    emit uiPrefsChanged();
}

void PortmasterBackend::setEntriesPerPage(int size) {
    const int norm = size <= 0 ? 0 : qBound(10, size, 500);
    if (m_entriesPerPage == norm) return;
    m_entriesPerPage = norm;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("entriesPerPage"), m_entriesPerPage);
    if (m_connModel) m_connModel->setPageSize(m_entriesPerPage);
    emit uiPrefsChanged();
}

void PortmasterBackend::setSidebarWidth(int width) {
    const int clamped = qBound(250, width, 560);
    if (m_sidebarWidth == clamped) return;
    m_sidebarWidth = clamped;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("sidebarWidth"), m_sidebarWidth);
    emit uiPrefsChanged();
}

void PortmasterBackend::setSideDashOpen(bool open) {
    if (m_sideDashOpen == open) return;
    m_sideDashOpen = open;
    if (!m_demoMode) QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("sideDashOpen"), m_sideDashOpen);
    emit uiPrefsChanged();
}

void PortmasterBackend::allowOrBlockConnectionGlobal(const QString& connId, bool allow) {
    for (const auto& c : m_connections) {
        if (c.id != connId) continue;
        QString dom = c.domain.trimmed();
        while (dom.startsWith('.')) dom.remove(0, 1);
        while (dom.endsWith('.')) dom.chop(1);
        const QString ip = c.ip.trimmed();
        const bool domIsIp = !dom.isEmpty() && !QHostAddress(dom).isNull();
        const QString pat = (dom.isEmpty() || domIsIp) ? (ip.isEmpty() ? dom : ip) : (QStringLiteral(".") + dom);
        if (pat.isEmpty()) return;
        const QString rule = QStringLiteral("%1 %2").arg(allow ? QStringLiteral("+") : QStringLiteral("-"), pat);
        const QString cfgKey = (c.direction == QLatin1String("inbound"))
            ? QStringLiteral("filter/serviceEndpoints")
            : QStringLiteral("filter/endpoints");
        promoteRuleToGlobal(cfgKey, rule);
        emit toastMessage(
            allow ? (m_ru ? QStringLiteral("Глобальное разрешение") : QStringLiteral("Global Rule Allowed"))
                  : (m_ru ? QStringLiteral("Глобальная блокировка") : QStringLiteral("Global Rule Blocked")),
            rule,
            false);
        return;
    }
}

void PortmasterBackend::allowOrBlockConnection(const QString& connId, bool allow) {
    for (auto& c : m_connections) {
        if (c.id != connId) continue;
        QString dbKey = !c.profileKey.isEmpty()
                            ? c.profileKey
                            : (c.profile.startsWith(QLatin1String("core:"))
                                   ? c.profile
                                   : QStringLiteral("core:profiles/%1").arg(c.profile.contains('/') ? c.profile : QStringLiteral("local/") + c.profile));
        QString dom = c.domain.trimmed();
        while (dom.startsWith('.')) dom.remove(0, 1);
        while (dom.endsWith('.')) dom.chop(1);
        const QString ip = c.ip.trimmed();
        const bool domIsIp = !dom.isEmpty() && !QHostAddress(dom).isNull();
        const QString pat = (dom.isEmpty() || domIsIp) ? (ip.isEmpty() ? dom : ip) : (QStringLiteral(".") + dom);
        if (pat.isEmpty()) return;

        const QString rule = QStringLiteral("%1 %2").arg(allow ? QStringLiteral("+") : QStringLiteral("-"), pat);
        if (m_demoMode) {
            c.verdict = allow ? QStringLiteral("permit") : QStringLiteral("block");
            c.reason = allow ? QStringLiteral("Permitted by demo rule") : QStringLiteral("Blocked by demo rule");
            addAppRule(dbKey, rule);
            rebuildConnectionsCache();
            rebuildAppsCache();
            if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
            return;
        }
        if (m_profiles.contains(dbKey)) {
            addAppRule(dbKey, rule);
            emit toastMessage(
                allow ? (m_ru ? QStringLiteral("Правило разрешено") : QStringLiteral("Rule permitted"))
                      : (m_ru ? QStringLiteral("Правило заблокировано") : QStringLiteral("Rule blocked")),
                rule,
                false);
        }
        return;
    }
}

void PortmasterBackend::clearHistory() {
    if (m_demoMode) {
        m_connections.clear();
        m_connSeqById.clear();
        m_liveBwBins.clear();
        m_liveInetBwBins.clear();
        m_connHeadSeq = 0;
        m_historyLoaded = true;
        rebuildConnectionsCache();
        rebuildAppsCache();
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/netquery/history/clear"), "{}", QStringLiteral("application/json"), [this](int code, const QByteArray&, const QString&) {
        if (code >= 200 && code < 300) {
            m_connections.clear();
            m_connSeqById.clear();
            m_liveBwBins.clear();
            m_liveInetBwBins.clear();
            m_connHeadSeq = 0;
            m_historyLoaded = true;
            rebuildConnectionsCache();
            scheduleAppsTickRebuild();
        }
    });
}

void PortmasterBackend::setHistoryLimit(int limit) {
    const int clamped = qBound(500, limit, 50000);
    if (m_historyLimit == clamped) return;
    m_historyLimit = clamped;
    QSettings qs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
    qs.setValue(QStringLiteral("historyLimit"), m_historyLimit);
    emit historyConfigChanged();
    if (static_cast<int>(m_connections.size()) > m_historyLimit) {
        m_connections.resize(static_cast<size_t>(m_historyLimit));
        m_connections.shrink_to_fit();
        m_connections.shrink_to_fit();
        m_connSeqById.clear();
        m_connHeadSeq = static_cast<qint64>(m_connections.size());
        m_connSeqById.reserve(static_cast<int>(m_connections.size()));
        for (size_t i = 0; i < m_connections.size(); ++i) {
            const QString& cid = m_connections[i].id;
            if (!cid.isEmpty()) m_connSeqById.insert(cid, m_connHeadSeq - static_cast<qint64>(i));
        }
        rebuildConnectionsCache();
    } else if (!m_demoMode) {
        loadHistoryFromDb(true);
    } else {
        rebuildConnectionsCache();
    }
}

void PortmasterBackend::refreshHistory() {
    if (!m_demoMode) loadHistoryFromDb(true);
}

QString PortmasterBackend::countryFlagUrl(const QString& code) const {
    QString up = code.trimmed().toUpper();
    if (up == QLatin1String("UK")) up = QStringLiteral("GB");
    if (up.size() != 2) return QString();
    const QString rcPath = QStringLiteral(":/qt/qml/Portmaster/flags/%1.png").arg(up);
    return QFile::exists(rcPath) ? (QStringLiteral("qrc") + rcPath) : QString();
}

QString PortmasterBackend::countryName(const QString& code) const {
    const QString up = code.trimmed().toUpper();
    if (up.isEmpty()) return QString();
    if (m_countryNames.contains(up)) return m_countryNames.value(up);
    if (up == QLatin1String("UK") && m_countryNames.contains(QStringLiteral("GB"))) {
        return m_countryNames.value(QStringLiteral("GB"));
    }
    static const QHash<QString, QString> fallbackNames{
        {QStringLiteral("SG"), QStringLiteral("Singapore")},
        {QStringLiteral("HK"), QStringLiteral("Hong Kong")},
        {QStringLiteral("MO"), QStringLiteral("Macao")},
        {QStringLiteral("MC"), QStringLiteral("Monaco")},
        {QStringLiteral("MT"), QStringLiteral("Malta")},
        {QStringLiteral("BH"), QStringLiteral("Bahrain")},
        {QStringLiteral("LI"), QStringLiteral("Liechtenstein")},
        {QStringLiteral("AD"), QStringLiteral("Andorra")},
        {QStringLiteral("SM"), QStringLiteral("San Marino")},
        {QStringLiteral("GI"), QStringLiteral("Gibraltar")},
        {QStringLiteral("VA"), QStringLiteral("Vatican City")},
        {QStringLiteral("SC"), QStringLiteral("Seychelles")},
        {QStringLiteral("MU"), QStringLiteral("Mauritius")},
        {QStringLiteral("MV"), QStringLiteral("Maldives")},
    };
    return fallbackNames.value(up, up);
}

void PortmasterBackend::toggleGlobalVpn() {
    updateSetting(QStringLiteral("spn/use"), !globalVpn());
}

void PortmasterBackend::resetAllAppOverrides() {
    m_api->httpPost(QStringLiteral("/api/v1/profiles/reset-routing"), "{}", QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::toggleXrayConnect() {
    bool conn = m_xrayStatusMap.value(QStringLiteral("connected")).toBool();
    if (m_demoMode) {
        m_xrayStatusMap.insert(QStringLiteral("connected"), !conn);
        if (!conn && m_xrayStatusMap.value(QStringLiteral("nodeName")).toString().isEmpty() && !m_xrayNodesList.isEmpty()) {
            const QVariantMap first = m_xrayNodesList.first().toMap();
            m_xrayStatusMap.insert(QStringLiteral("activeNodeId"), first.value(QStringLiteral("id")));
            m_xrayStatusMap.insert(QStringLiteral("nodeName"), first.value(QStringLiteral("name")));
            m_xrayStatusMap.insert(QStringLiteral("exitCountry"), first.value(QStringLiteral("country")));
            m_xrayStatusMap.insert(QStringLiteral("latencyMs"), first.value(QStringLiteral("latencyMs")));
        }
        rebuildMapPins();
        emit xrayChanged();
        updateTrayIcon();
        return;
    }
    const QString ep = conn ? QStringLiteral("/api/v1/xray/disconnect") : QStringLiteral("/api/v1/xray/connect-last");
    m_api->httpPost(ep, "{}", QStringLiteral("application/json"), [this](int, const QByteArray&, const QString&) {
        refreshHttpData();
    });
}

void PortmasterBackend::connectNode(const QString& nodeId) {
    if (m_demoMode) {
        for (const QVariant& nv : m_xrayNodesList) {
            const QVariantMap m = nv.toMap();
            if (m.value(QStringLiteral("id")).toString() == nodeId) {
                m_xrayStatusMap.insert(QStringLiteral("connected"), true);
                m_xrayStatusMap.insert(QStringLiteral("activeNodeId"), nodeId);
                m_xrayStatusMap.insert(QStringLiteral("nodeName"), m.value(QStringLiteral("name")));
                m_xrayStatusMap.insert(QStringLiteral("exitCountry"), m.value(QStringLiteral("country")));
                m_xrayStatusMap.insert(QStringLiteral("latencyMs"), m.value(QStringLiteral("latencyMs")));
                break;
            }
        }
        rebuildMapPins();
        emit xrayChanged();
        updateTrayIcon();
        return;
    }
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("nodeId"), nodeId}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/xray/connect"), body, QStringLiteral("application/json"), [this](int, const QByteArray&, const QString&) {
        refreshHttpData();
    });
}

void PortmasterBackend::addSubscription(const QString& url, const QString& hwid, bool randomHwid) {
    QJsonObject obj{{QStringLiteral("url"), url.trimmed()}};
    if (!hwid.trimmed().isEmpty()) {
        obj.insert(QStringLiteral("hwid"), hwid.trimmed());
    } else if (randomHwid) {
        obj.insert(QStringLiteral("randomHwid"), true);
    }
    QByteArray body = QJsonDocument(obj).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/xray/subscriptions"), body, QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString& err) {
        refreshHttpData();
        if (code != 200) {
            const QString apiMsg = QJsonDocument::fromJson(resp).object().value(QStringLiteral("error")).toString().trimmed();
            const QString msg = !apiMsg.isEmpty() ? apiMsg : err;
            emit toastMessage(QStringLiteral("Xray"),
                msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось добавить подписку.") : QStringLiteral("Failed to add subscription.")) : msg,
                true);
        }
    });
}

void PortmasterBackend::updateSubscriptionHwid(const QString& id, const QString& hwid, bool randomHwid) {
    QJsonObject obj{{QStringLiteral("id"), id}};
    if (randomHwid) {
        obj.insert(QStringLiteral("randomHwid"), true);
    } else {
        obj.insert(QStringLiteral("hwid"), hwid.trimmed());
    }
    QByteArray body = QJsonDocument(obj).toJson();
    m_api->httpPut(QStringLiteral("/api/v1/xray/subscriptions"), body, QStringLiteral("application/json"), [this](int code, const QByteArray&, const QString&) {
        refreshHttpData();
        if (code == 200) {
            emit toastMessage(QStringLiteral("Xray"),
                m_ru ? QStringLiteral("HWID обновлён и подписка перезагружена.") : QStringLiteral("HWID updated and subscription refreshed."),
                false);
        }
    });
}

void PortmasterBackend::addManualLink(const QString& links) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("links"), links.trimmed()}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/xray/nodes/manual"), body, QStringLiteral("application/json"), [this](int, const QByteArray&, const QString&) {
        refreshHttpData();
    });
}

void PortmasterBackend::refreshSubscription(const QString& id) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("id"), id}}).toJson();
    m_api->httpPut(QStringLiteral("/api/v1/xray/subscriptions"), body, QStringLiteral("application/json"), [this](int, const QByteArray&, const QString&) {
        refreshHttpData();
    });
}

void PortmasterBackend::refreshAllSubscriptions() {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Xray"), m_ru ? QStringLiteral("Подписки обновлены (демо).") : QStringLiteral("Subscriptions refreshed (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/xray/subscriptions/refresh-all"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString&) {
            const int n = QJsonDocument::fromJson(resp).object().value(QStringLiteral("nodes")).toInt(0);
            emit toastMessage(QStringLiteral("Xray"),
                m_ru ? (code == 200 ? QStringLiteral("Подписки обновлены (узлов: %1).").arg(n) : QStringLiteral("Не удалось обновить подписки."))
                     : (code == 200 ? QStringLiteral("Subscriptions refreshed (%1 nodes).").arg(n) : QStringLiteral("Failed to refresh subscriptions.")),
                code != 200);
            refreshHttpData();
        });
}

void PortmasterBackend::refreshNodeLocations() {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("GeoIP"), m_ru ? QStringLiteral("Локации узлов обновлены (демо).") : QStringLiteral("Node locations refreshed (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/xray/nodes/refresh-geo"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString&) {
            const int updated = QJsonDocument::fromJson(resp).object().value(QStringLiteral("updated")).toInt(0);
            emit toastMessage(QStringLiteral("GeoIP"),
                m_ru ? (code == 200 ? QStringLiteral("Локации узлов обновлены (изменено: %1).").arg(updated) : QStringLiteral("Не удалось обновить локации узлов."))
                     : (code == 200 ? QStringLiteral("Node locations refreshed (%1 updated).").arg(updated) : QStringLiteral("Failed to refresh node locations.")),
                code != 200);
            refreshHttpData();
        });
}

void PortmasterBackend::deleteSubscription(const QString& id) {
    m_api->httpDelete(QStringLiteral("/api/v1/xray/subscriptions/") + QString::fromUtf8(QUrl::toPercentEncoding(id)), [this](int, const QByteArray&, const QString&) {
        refreshHttpData();
    });
}

static QString extractApiErrorMsg(const QByteArray& resp, const QString& netErr) {
    const QJsonDocument doc = QJsonDocument::fromJson(resp);
    if (doc.isObject()) {
        const QString jsonErr = doc.object().value(QStringLiteral("error")).toString().trimmed();
        if (!jsonErr.isEmpty()) return jsonErr;
    }
    const QString textErr = QString::fromUtf8(resp).trimmed();
    if (!textErr.isEmpty()) return textErr.left(280);
    return netErr.trimmed();
}

void PortmasterBackend::downloadXrayBinary() {
    m_api->httpPost(QStringLiteral("/api/v1/xray/download-binary"), "{}", QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString& netErr) {
        const QString errMsg = code == 200 ? QString() : extractApiErrorMsg(resp, netErr);
        emit toastMessage(QStringLiteral("Xray"),
            m_ru ? (code == 200 ? QStringLiteral("xray-rust скачан/обновлён.") : (errMsg.isEmpty() ? QStringLiteral("Не удалось скачать xray-rust.") : (QStringLiteral("Не удалось скачать xray-rust: ") + errMsg)))
                 : (code == 200 ? QStringLiteral("xray-rust downloaded/updated.") : (errMsg.isEmpty() ? QStringLiteral("Failed to download xray-rust.") : (QStringLiteral("Failed to download xray-rust: ") + errMsg))),
            code != 200);
        fetchXrayUpdates(true);
        refreshHttpData();
    });
}

void PortmasterBackend::downloadGeodata() {
    downloadGeodataWithSource(QString(), QString(), QString());
}

void PortmasterBackend::downloadGeodataWithSource(const QString& source, const QString& geoipUrl, const QString& geositeUrl) {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("GeoIP & GeoSite"), m_ru ? QStringLiteral("Гео-базы обновлены (демо).") : QStringLiteral("Geodata updated (demo)."), false);
        return;
    }
    QJsonObject payload;
    if (!source.trimmed().isEmpty()) payload.insert(QStringLiteral("source"), source.trimmed());
    if (!geoipUrl.trimmed().isEmpty() || source.trimmed() == QLatin1String("custom")) {
        payload.insert(QStringLiteral("geoipUrl"), geoipUrl.trimmed());
    }
    if (!geositeUrl.trimmed().isEmpty() || source.trimmed() == QLatin1String("custom")) {
        payload.insert(QStringLiteral("geositeUrl"), geositeUrl.trimmed());
    }
    const QByteArray body = QJsonDocument(payload).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/xray/download-geodata"), body, QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString& netErr) {
        const QString errMsg = code == 200 ? QString() : extractApiErrorMsg(resp, netErr);
        emit toastMessage(QStringLiteral("GeoIP & GeoSite"),
            m_ru ? (code == 200 ? QStringLiteral("geoip.dat и geosite.dat обновлены.") : (errMsg.isEmpty() ? QStringLiteral("Не удалось обновить гео-базы.") : errMsg))
                 : (code == 200 ? QStringLiteral("geoip.dat & geosite.dat updated.") : (errMsg.isEmpty() ? QStringLiteral("Failed to update geodata.") : errMsg)),
            code != 200);
        fetchGeodataHints();
        fetchXrayUpdates(true);
        refreshHttpData();
    });
}

void PortmasterBackend::fetchXrayUpdates(bool force) {
    if (m_demoMode || !m_api->isConnected()) return;
    const QString ep = force
        ? QStringLiteral("/api/v1/xray/updates?force=1")
        : QStringLiteral("/api/v1/xray/updates");
    m_api->httpGet(ep, [this](int code, const QByteArray& body, const QString&) {
        if (code != 200) return;
        m_xrayUpdatesMap = QJsonDocument::fromJson(body).object().toVariantMap();
        emit xrayUpdatesChanged();
    });
}

void PortmasterBackend::refreshXrayUpdates() {
    fetchXrayUpdates(true);
}

void PortmasterBackend::setXrayPingMode(const QString& mode) {
    const QString m = mode.trimmed().toLower();
    const QString norm = (m == QLatin1String("icmp") || m == QLatin1String("http")) ? m : QStringLiteral("tcp");
    if (m_xrayPingMode == norm) return;
    m_xrayPingMode = norm;
    if (!m_demoMode) {
        QSettings(QStringLiteral("portmaster"), QStringLiteral("qt-ui")).setValue(QStringLiteral("xrayPingMode"), m_xrayPingMode);
    }
    emit xrayPingModeChanged();
}

void PortmasterBackend::checkNodeSpeed(const QString& nodeId) {
    if (nodeId.isEmpty()) return;
    const QString pingMode = m_xrayPingMode;
    if (m_demoMode) {
        m_nodeSpeedTests.insert(nodeId, QVariantMap{
            {QStringLiteral("running"), false},
            {QStringLiteral("ok"), true},
            {QStringLiteral("mode"), pingMode},
            {QStringLiteral("minMs"), pingMode == QLatin1String("icmp") ? 18 : (pingMode == QLatin1String("http") ? 64 : 24)},
            {QStringLiteral("avgMs"), pingMode == QLatin1String("icmp") ? 20 : (pingMode == QLatin1String("http") ? 72 : 27)},
            {QStringLiteral("samples"), 3},
        });
        emit nodeSpeedChanged();
        return;
    }
    m_nodeSpeedTests.insert(nodeId, QVariantMap{
        {QStringLiteral("running"), true},
        {QStringLiteral("ok"), false},
        {QStringLiteral("mode"), pingMode},
    });
    emit nodeSpeedChanged();
    const QByteArray body = QJsonDocument(QJsonObject{
        {QStringLiteral("nodeId"), nodeId},
        {QStringLiteral("mode"), pingMode}
    }).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/xray/check-node"), body, QStringLiteral("application/json"),
        [this, nodeId, pingMode](int code, const QByteArray& resp, const QString& err) {
            QVariantMap result{
                {QStringLiteral("running"), false},
                {QStringLiteral("ok"), false},
                {QStringLiteral("mode"), pingMode},
            };
            if (code == 200) {
                const QVariantMap parsed = QJsonDocument::fromJson(resp).object().toVariantMap();
                const bool ok = parsed.value(QStringLiteral("ok")).toBool();
                const QString apiErr = parsed.value(QStringLiteral("error")).toString();
                if (!parsed.value(QStringLiteral("mode")).toString().isEmpty()) {
                    result.insert(QStringLiteral("mode"), parsed.value(QStringLiteral("mode")).toString());
                }
                result.insert(QStringLiteral("ok"), ok);
                if (ok) {
                    result.insert(QStringLiteral("minMs"), parsed.value(QStringLiteral("min_ms")));
                    result.insert(QStringLiteral("avgMs"), parsed.value(QStringLiteral("avg_ms")));
                    result.insert(QStringLiteral("samples"), parsed.value(QStringLiteral("samples")));
                } else {
                    result.insert(QStringLiteral("error"), apiErr.isEmpty() ? QStringLiteral("check failed") : apiErr);
                }
            } else {
                result.insert(QStringLiteral("error"), err.isEmpty() ? QStringLiteral("check failed") : err);
            }
            m_nodeSpeedTests.insert(nodeId, result);
            emit nodeSpeedChanged();
        });
}

void PortmasterBackend::runSpeedTest() {
    if (m_demoMode) {
        m_speedTestMap = QVariantMap{
            {QStringLiteral("running"), false},
            {QStringLiteral("ok"), true},
            {QStringLiteral("downloadMbps"), 87.4},
            {QStringLiteral("downloadBytes"), 5242880},
            {QStringLiteral("elapsedMs"), 480},
        };
        emit speedTestChanged();
        return;
    }
    m_speedTestMap = QVariantMap{{QStringLiteral("running"), true}};
    emit speedTestChanged();
    m_api->httpPost(QStringLiteral("/api/v1/xray/speedtest"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& err) {
            QVariantMap result{
                {QStringLiteral("running"), false},
                {QStringLiteral("ok"), false},
            };
            if (code == 200) {
                const QVariantMap parsed = QJsonDocument::fromJson(resp).object().toVariantMap();
                const bool ok = parsed.value(QStringLiteral("ok")).toBool();
                const QString apiErr = parsed.value(QStringLiteral("error")).toString();
                result.insert(QStringLiteral("ok"), ok);
                if (ok) {
                    result.insert(QStringLiteral("downloadMbps"), parsed.value(QStringLiteral("download_bps")).toDouble() / 1000000.0);
                    result.insert(QStringLiteral("downloadBytes"), parsed.value(QStringLiteral("download_bytes")));
                    result.insert(QStringLiteral("elapsedMs"), parsed.value(QStringLiteral("elapsed_ms")));
                } else {
                    result.insert(QStringLiteral("error"), apiErr.isEmpty() ? QStringLiteral("speed test failed") : apiErr);
                }
            } else {
                result.insert(QStringLiteral("error"), err.isEmpty() ? QStringLiteral("speed test failed") : err);
            }
            m_speedTestMap = result;
            emit speedTestChanged();
        });
}

void PortmasterBackend::fetchGeodataHints() {
    m_api->httpGet(QStringLiteral("/api/v1/xray/geodata/hints"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) {
            m_geodataHints = QJsonDocument::fromJson(body).object().toVariantMap();
            emit geodataHintsChanged();
        }
    });
}

void PortmasterBackend::openNodeEditor(const QString& nodeId) {
    if (nodeId.isEmpty()) return;
    if (m_demoMode) {
        openDemoNodeEditor(nodeId);
        return;
    }
    const QString ep = QStringLiteral("/api/v1/xray/nodes/") + QString::fromUtf8(QUrl::toPercentEncoding(nodeId));
    m_api->httpGet(ep, [this](int code, const QByteArray& body, const QString& err) {
        if (code == 200) {
            m_editingNode = QJsonDocument::fromJson(body).object().toVariantMap();
            emit editingNodeChanged();
        } else {
            emit toastMessage(QStringLiteral("Xray"),
                err.isEmpty() ? (m_ru ? QStringLiteral("Не удалось открыть параметры узла") : QStringLiteral("Failed to open node settings")) : err,
                true);
        }
    });
}

void PortmasterBackend::clearEditingNode() {
    m_editingNode.clear();
    emit editingNodeChanged();
}

void PortmasterBackend::saveNodeEdit(const QString& nodeId, const QVariantMap& fields) {
    if (nodeId.isEmpty()) return;
    if (m_demoMode) {
        for (int i = 0; i < m_xrayNodesList.size(); ++i) {
            QVariantMap m = m_xrayNodesList[i].toMap();
            if (m.value(QStringLiteral("id")).toString() == nodeId) {
                for (auto it = fields.cbegin(); it != fields.cend(); ++it) {
                    m.insert(it.key(), it.value());
                }
                m_xrayNodesList[i] = m;
                break;
            }
        }
        m_editingNode.clear();
        emit editingNodeChanged();
        emit xrayChanged();
        emit toastMessage(QStringLiteral("Xray"), m_ru ? QStringLiteral("Узел и правила сохранены.") : QStringLiteral("Node updated."), false);
        return;
    }
    const QString ep = QStringLiteral("/api/v1/xray/nodes/") + QString::fromUtf8(QUrl::toPercentEncoding(nodeId));
    const QByteArray payload = QJsonDocument(QJsonObject::fromVariantMap(fields)).toJson(QJsonDocument::Compact);
    m_api->httpPut(ep, payload, QStringLiteral("application/json"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) {
            m_editingNode.clear();
            emit editingNodeChanged();
            emit toastMessage(QStringLiteral("Xray"), m_ru ? QStringLiteral("Узел и правила сохранены.") : QStringLiteral("Node updated."), false);
            refreshHttpData();
        } else {
            const QString msg = QJsonDocument::fromJson(body).object().value(QStringLiteral("error")).toString(QString::fromUtf8(body));
            emit toastMessage(QStringLiteral("Xray"),
                msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка сохранения узла") : QStringLiteral("Failed to save node")) : msg,
                true);
        }
    });
}

void PortmasterBackend::deleteNode(const QString& nodeId) {
    if (nodeId.isEmpty()) return;
    const QString ep = QStringLiteral("/api/v1/xray/nodes/") + QString::fromUtf8(QUrl::toPercentEncoding(nodeId));
    m_api->httpDelete(ep, [this](int code, const QByteArray&, const QString&) {
        if (code == 200) {
            m_editingNode.clear();
            emit editingNodeChanged();
            emit toastMessage(QStringLiteral("Xray"), m_ru ? QStringLiteral("Узел удалён.") : QStringLiteral("Node deleted."), false);
            refreshHttpData();
        }
    });
}

void PortmasterBackend::addGlobalRule(const QString& rule) {
    const QString trimmed = rule.trimmed();
    if (trimmed.isEmpty()) return;
    applyPreset(QStringLiteral("xray/rules"), {trimmed}, true);
}

void PortmasterBackend::startZapret() {
    if (m_demoMode) {
        m_zapretStatusMap.insert(QStringLiteral("enabled"), true);
        m_zapretStatusMap.insert(QStringLiteral("running"), true);
        emit zapretChanged();
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret запущен (демо).") : QStringLiteral("Zapret started (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/zapret/start"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretStatusMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
                emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret запущен.") : QStringLiteral("Zapret started."), false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось запустить Zapret.") : QStringLiteral("Failed to start Zapret.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

void PortmasterBackend::stopZapret() {
    if (m_demoMode) {
        m_zapretStatusMap.insert(QStringLiteral("enabled"), false);
        m_zapretStatusMap.insert(QStringLiteral("running"), false);
        emit zapretChanged();
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret остановлен (демо).") : QStringLiteral("Zapret stopped (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/zapret/stop"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretStatusMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
                emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret остановлен.") : QStringLiteral("Zapret stopped."), false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось остановить Zapret.") : QStringLiteral("Failed to stop Zapret.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

void PortmasterBackend::restartZapret() {
    if (m_demoMode) {
        m_zapretStatusMap.insert(QStringLiteral("enabled"), true);
        m_zapretStatusMap.insert(QStringLiteral("running"), true);
        emit zapretChanged();
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret перезапущен (демо).") : QStringLiteral("Zapret restarted (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/zapret/restart"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretStatusMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
                emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Zapret перезапущен.") : QStringLiteral("Zapret restarted."), false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось перезапустить Zapret.") : QStringLiteral("Failed to restart Zapret.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

static QString normalizeZapretFlavor(const QString& flavor) {
    const QString fl = flavor.trimmed().toLower();
    if (fl == QLatin1String("native") || fl == QLatin1String("rust") || fl == QLatin1String("builtin")) {
        return QStringLiteral("native");
    }
    if (fl == QLatin1String("byedpi") || fl == QLatin1String("ciadpi")) {
        return QStringLiteral("byedpi");
    }
    if (fl == QLatin1String("flowseal")) {
        return QStringLiteral("flowseal");
    }
    return QStringLiteral("zapret2");
}

void PortmasterBackend::downloadZapret(const QString& flavor) {
    const QString fl = normalizeZapretFlavor(flavor);
    if (m_demoMode) {
        if (fl == QLatin1String("byedpi")) {
            m_zapretStatusMap.insert(QStringLiteral("byedpiInstalled"), true);
            QVariantMap bd = m_zapretUpdatesMap.value(QStringLiteral("byedpi")).toMap();
            bd.insert(QStringLiteral("installed"), true);
            bd.insert(QStringLiteral("updateAvailable"), false);
            bd.insert(QStringLiteral("status"), QStringLiteral("up-to-date"));
            m_zapretUpdatesMap.insert(QStringLiteral("byedpi"), bd);
        } else if (fl == QLatin1String("zapret2")) {
            m_zapretStatusMap.insert(QStringLiteral("zapret2Installed"), true);
            QVariantMap z2 = m_zapretUpdatesMap.value(QStringLiteral("zapret2")).toMap();
            z2.insert(QStringLiteral("installed"), true);
            z2.insert(QStringLiteral("updateAvailable"), false);
            z2.insert(QStringLiteral("status"), QStringLiteral("up-to-date"));
            m_zapretUpdatesMap.insert(QStringLiteral("zapret2"), z2);
        } else {
            m_zapretStatusMap.insert(QStringLiteral("flowsealInstalled"), true);
            QVariantMap fs = m_zapretUpdatesMap.value(QStringLiteral("flowseal")).toMap();
            fs.insert(QStringLiteral("installed"), true);
            fs.insert(QStringLiteral("updateAvailable"), false);
            fs.insert(QStringLiteral("status"), QStringLiteral("up-to-date"));
            m_zapretUpdatesMap.insert(QStringLiteral("flowseal"), fs);
        }
        emit zapretChanged();
        emit zapretUpdatesChanged();
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Компонент %1 обновлён (демо).").arg(fl) : QStringLiteral("%1 updated (demo).").arg(fl), false);
        return;
    }
    const QByteArray payload = QJsonDocument(QJsonObject{{QStringLiteral("flavor"), fl}}).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/zapret/download"), payload, QStringLiteral("application/json"),
        [this, fl](int code, const QByteArray& resp, const QString& netErr) {
            const QString errMsg = code == 200 ? QString() : extractApiErrorMsg(resp, netErr);
            const QString tag = QJsonDocument::fromJson(resp).object().value(QStringLiteral("tag")).toString();
            emit toastMessage(QStringLiteral("Zapret"),
                m_ru ? (code == 200 ? QStringLiteral("%1 установлен (%2).").arg(fl, tag)
                                    : (errMsg.isEmpty() ? QStringLiteral("Ошибка загрузки %1.").arg(fl) : (QStringLiteral("Ошибка загрузки %1: ").arg(fl) + errMsg)))
                     : (code == 200 ? QStringLiteral("%1 installed (%2).").arg(fl, tag)
                                    : (errMsg.isEmpty() ? QStringLiteral("Failed to download %1.").arg(fl) : (QStringLiteral("Failed to download %1: ").arg(fl) + errMsg))),
                code != 200);
            fetchZapretUpdates(true);
            refreshHttpData();
        });
}

void PortmasterBackend::fetchZapretUpdates(bool force) {
    if (m_demoMode || !m_api->isConnected()) return;
    const QString ep = force
        ? QStringLiteral("/api/v1/zapret/updates?force=1")
        : QStringLiteral("/api/v1/zapret/updates");
    m_api->httpGet(ep, [this](int code, const QByteArray& body, const QString&) {
        if (code != 200) return;
        m_zapretUpdatesMap = QJsonDocument::fromJson(body).object().toVariantMap();
        emit zapretUpdatesChanged();
    });
}

void PortmasterBackend::refreshZapretUpdates() {
    fetchZapretUpdates(true);
}

void PortmasterBackend::selectZapretProfile(const QString& id, const QString& flavor, bool apply) {
    const QString trimmedId = id.trimmed();
    if (trimmedId.isEmpty()) return;
    const QString fl = flavor.trimmed().toLower();
    if (m_demoMode) {
        m_zapretStatusMap.insert(QStringLiteral("activeProfileId"), trimmedId);
        m_zapretStatusMap.insert(QStringLiteral("activeProfileName"), resolveZapretProfileName(m_zapretProfilesList, trimmedId));
        if (!fl.isEmpty()) m_zapretStatusMap.insert(QStringLiteral("flavor"), fl);
        if (apply) {
            m_zapretStatusMap.insert(QStringLiteral("enabled"), true);
            m_zapretStatusMap.insert(QStringLiteral("running"), true);
        }
        emit zapretChanged();
        return;
    }
    QJsonObject obj{
        {QStringLiteral("id"), trimmedId},
        {QStringLiteral("apply"), apply},
    };
    if (!fl.isEmpty()) obj.insert(QStringLiteral("flavor"), fl);
    m_api->httpPost(QStringLiteral("/api/v1/zapret/select-profile"),
        QJsonDocument(obj).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretStatusMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось применить стратегию.") : QStringLiteral("Failed to apply strategy.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

void PortmasterBackend::saveZapretProfile(const QVariantMap& fields) {
    QVariantMap prof = fields;
    if (prof.value(QStringLiteral("id")).toString().trimmed().isEmpty()) {
        prof.insert(QStringLiteral("id"), QStringLiteral("custom-%1").arg(QDateTime::currentSecsSinceEpoch()));
    }
    if (m_demoMode) {
        const QString id = prof.value(QStringLiteral("id")).toString();
        bool replaced = false;
        for (int i = 0; i < m_zapretProfilesList.size(); ++i) {
            if (m_zapretProfilesList[i].toMap().value(QStringLiteral("id")).toString() == id) {
                m_zapretProfilesList[i] = prof;
                replaced = true;
                break;
            }
        }
        if (!replaced) m_zapretProfilesList.append(prof);
        emit zapretChanged();
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Стратегия сохранена (демо).") : QStringLiteral("Strategy saved (demo)."), false);
        return;
    }
    const QByteArray payload = QJsonDocument(QJsonObject::fromVariantMap(prof)).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/zapret/profiles"), payload, QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Стратегия сохранена.") : QStringLiteral("Strategy saved."), false);
                m_lastZapretProfilesBytes.clear();
                refreshHttpData();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка сохранения стратегии.") : QStringLiteral("Failed to save strategy.")) : msg,
                    true);
            }
        });
}

void PortmasterBackend::deleteZapretProfile(const QString& id) {
    const QString trimmed = id.trimmed();
    if (trimmed.isEmpty()) return;
    if (m_demoMode) {
        for (int i = m_zapretProfilesList.size() - 1; i >= 0; --i) {
            if (m_zapretProfilesList[i].toMap().value(QStringLiteral("id")).toString() == trimmed) {
                m_zapretProfilesList.removeAt(i);
            }
        }
        emit zapretChanged();
        return;
    }
    const QString ep = QStringLiteral("/api/v1/zapret/profiles/") + QString::fromUtf8(QUrl::toPercentEncoding(trimmed));
    m_api->httpDelete(ep, [this](int code, const QByteArray& resp, const QString& netErr) {
        if (code == 200) {
            m_lastZapretProfilesBytes.clear();
            emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Стратегия удалена.") : QStringLiteral("Strategy removed."), false);
            refreshHttpData();
        } else {
            const QString msg = extractApiErrorMsg(resp, netErr);
            emit toastMessage(QStringLiteral("Zapret"),
                msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось удалить стратегию.") : QStringLiteral("Failed to delete strategy.")) : msg,
                true);
        }
    });
}

void PortmasterBackend::setWindowsMode(const QString& mode) {
    const QString m = mode.trimmed().toLower() == QLatin1String("zapret")
        ? QStringLiteral("zapret")
        : QStringLiteral("portmaster");
    if (m_demoMode) {
        const bool isZapret = (m == QLatin1String("zapret"));
        m_zapretStatusMap.insert(QStringLiteral("windowsMode"), m);
        m_zapretStatusMap.insert(QStringLiteral("firewallPausedByZapret"), isZapret);
        m_zapretStatusMap.insert(QStringLiteral("windowsFirewallActive"), !isZapret);
        emit zapretChanged();
        emit toastMessage(QStringLiteral("Mode"),
            isZapret
                ? (m_ru ? QStringLiteral("Режим Zapret активен (демо).") : QStringLiteral("Zapret mode active (demo)."))
                : (m_ru ? QStringLiteral("Режим Portmaster активен (демо).") : QStringLiteral("Portmaster mode active (demo).")),
            false);
        return;
    }
    const QByteArray payload = QJsonDocument(QJsonObject{{QStringLiteral("mode"), m}}).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/zapret/windows-mode"), payload, QStringLiteral("application/json"),
        [this, m](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretStatusMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
                const bool isZapret = (m == QLatin1String("zapret"));
                emit toastMessage(QStringLiteral("Portmaster"),
                    isZapret
                        ? (m_ru ? QStringLiteral("Включён режим Zapret (WinDivert). Фаервол Portmaster на паузе.")
                                : QStringLiteral("Switched to Zapret (WinDivert) mode. Portmaster firewall paused."))
                        : (m_ru ? QStringLiteral("Включён режим Portmaster. Фаервол активен.")
                                : QStringLiteral("Switched to Portmaster mode. Firewall active.")),
                    false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось переключить режим.") : QStringLiteral("Failed to switch mode.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

void PortmasterBackend::setZapretWatchdog(bool enabled, bool checkNow) {
    if (m_demoMode) {
        m_zapretStatusMap.insert(QStringLiteral("watchdogEnabled"), enabled);
        m_zapretStatusMap.insert(QStringLiteral("watchdogStatus"), enabled ? QStringLiteral("healthy") : QStringLiteral("disabled"));
        emit zapretChanged();
        return;
    }
    const QJsonObject body{{QStringLiteral("enabled"), enabled}, {QStringLiteral("checkNow"), checkNow}};
    m_api->httpPost(QStringLiteral("/api/v1/zapret/watchdog"),
        QJsonDocument(body).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this, checkNow](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                const QJsonObject obj = QJsonDocument::fromJson(resp).object();
                m_zapretStatusMap = obj.toVariantMap();
                m_lastZapretStatusBytes = resp;
                emit zapretChanged();
                const QString wdMsg = obj.value(QStringLiteral("watchdogMessage")).toString();
                if (!wdMsg.isEmpty()) {
                    emit toastMessage(QStringLiteral("Watchdog"), wdMsg, false);
                } else if (checkNow) {
                    emit toastMessage(QStringLiteral("Watchdog"),
                        m_ru ? QStringLiteral("Проверка завершена.") : QStringLiteral("Health check completed."),
                        false);
                }
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Watchdog"), msg.isEmpty() ? QStringLiteral("Failed") : msg, true);
            }
        });
}

void PortmasterBackend::checkZapretProfile(const QString& id, const QString& flavor, bool youtube, bool discord, bool quic) {
    const QString trimmed = id.trimmed();
    if (trimmed.isEmpty() || !m_zapretCheckingId.isEmpty()) return;
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Zapret"), m_ru ? QStringLiteral("Проверка завершена (демо).") : QStringLiteral("Check completed (demo)."), false);
        return;
    }
    m_zapretCheckingId = trimmed;
    emit zapretChanged();
    QJsonObject body{
        {QStringLiteral("id"), trimmed},
        {QStringLiteral("youtube"), youtube},
        {QStringLiteral("discord"), discord},
        {QStringLiteral("quic"), quic},
    };
    if (!flavor.trimmed().isEmpty()) body.insert(QStringLiteral("flavor"), flavor.trimmed().toLower());
    m_api->httpPost(QStringLiteral("/api/v1/zapret/check-one"),
        QJsonDocument(body).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this, trimmed](int code, const QByteArray& resp, const QString& netErr) {
            m_zapretCheckingId.clear();
            m_lastZapretProfilesBytes.clear();
            emit zapretChanged();
            if (code == 200) {
                const QJsonObject obj = QJsonDocument::fromJson(resp).object();
                const bool ytOk = obj.value(QStringLiteral("youtubeOk")).toBool();
                const bool dcOk = obj.value(QStringLiteral("discordOk")).toBool();
                const int pct = obj.value(QStringLiteral("successPercent")).toInt();
                const QString summary = QStringLiteral("YT %1 · DC %2 (%3%)")
                    .arg(ytOk ? QStringLiteral("✓") : QStringLiteral("✗"))
                    .arg(dcOk ? QStringLiteral("✓") : QStringLiteral("✗"))
                    .arg(pct);
                emit toastMessage(QStringLiteral("Zapret"), summary, !(ytOk || dcOk));
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка проверки стратегии.") : QStringLiteral("Strategy check failed.")) : msg,
                    true);
            }
            refreshHttpData();
        });
}

void PortmasterBackend::clearZapretChecks() {
    if (m_demoMode) return;
    m_api->httpDelete(QStringLiteral("/api/v1/zapret/checks"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_lastZapretProfilesBytes.clear();
                emit toastMessage(QStringLiteral("Zapret"),
                    m_ru ? QStringLiteral("Результаты проверок очищены.") : QStringLiteral("Check results cleared."),
                    false);
                refreshHttpData();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret"), msg.isEmpty() ? QStringLiteral("Failed") : msg, true);
            }
        });
}

void PortmasterBackend::runDpiDiagnostic() {
    if (m_demoMode) {
        m_dpiDiagnosticMap = QVariantMap{
            {QStringLiteral("internetOk"), true},
            {QStringLiteral("youtubeTlsOk"), true},
            {QStringLiteral("cap16kOk"), false},
            {QStringLiteral("discordTlsOk"), false},
            {QStringLiteral("summaryRu"), QStringLiteral("Демо: обнаружен 16KB cap на YouTube и блок Discord.")},
            {QStringLiteral("summaryEn"), QStringLiteral("Demo: 16KB cap on YouTube and Discord block detected.")},
        };
        emit zapretChanged();
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/zapret/diagnose"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_dpiDiagnosticMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                emit zapretChanged();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("DPI"), msg.isEmpty() ? QStringLiteral("Diagnostic failed") : msg, true);
            }
        });
}

void PortmasterBackend::markQuickSetupDone() {
    if (m_quickSetupDone) return;
    m_quickSetupDone = true;
    QSettings qs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
    qs.setValue(QStringLiteral("quickSetupDone"), true);
    qs.sync();
    emit settingsChanged();
}

void PortmasterBackend::applyRoutingPreset(const QString& presetId, const QStringList& extraRules) {
    QStringList rules;
    const QString id = presetId.trimmed().toLower();
    if (id == QLatin1String("ru_direct")) {
        rules = {
            QStringLiteral("- LAN"),
            QStringLiteral("- Localhost"),
            QStringLiteral("- geoip:private"),
            QStringLiteral("- geosite:private"),
            QStringLiteral("- geoip:ru"),
            QStringLiteral("- geosite:category-ru"),
            QStringLiteral("- .ru"),
            QStringLiteral("- .xn--p1ai"),
            QStringLiteral("- .su"),
        };
    } else if (id == QLatin1String("blocked_only")) {
        rules = {
            QStringLiteral("- LAN"),
            QStringLiteral("- Localhost"),
            QStringLiteral("- geoip:private"),
            QStringLiteral("- geosite:private"),
            QStringLiteral("+ geosite:youtube"),
            QStringLiteral("+ geosite:discord"),
            QStringLiteral("+ geosite:openai"),
            QStringLiteral("+ geosite:anthropic"),
            QStringLiteral("+ geosite:google-gemini"),
            QStringLiteral("+ geosite:xai"),
            QStringLiteral("+ .grok.com"),
            QStringLiteral("+ .x.ai"),
            QStringLiteral("+ geosite:instagram"),
            QStringLiteral("+ geosite:twitter"),
            QStringLiteral("+ geosite:facebook"),
            QStringLiteral("+ geosite:spotify"),
            QStringLiteral("- geoip:ru"),
            QStringLiteral("- geosite:category-ru"),
        };
    } else if (id == QLatin1String("gaming_split")) {
        rules = {
            QStringLiteral("- LAN"),
            QStringLiteral("- Localhost"),
            QStringLiteral("- geoip:private"),
            QStringLiteral("- geosite:private"),
            QStringLiteral("- geosite:category-games"),
            QStringLiteral("- geosite:steam"),
            QStringLiteral("- geosite:epicgames"),
            QStringLiteral("- geosite:battlenet"),
            QStringLiteral("- geosite:riot"),
            QStringLiteral("- geoip:ru"),
            QStringLiteral("- geosite:category-ru"),
            QStringLiteral("+ geosite:youtube"),
            QStringLiteral("+ geosite:discord"),
            QStringLiteral("+ geosite:openai"),
            QStringLiteral("+ geosite:anthropic"),
            QStringLiteral("+ geosite:google-gemini"),
            QStringLiteral("+ geosite:xai"),
            QStringLiteral("+ .grok.com"),
            QStringLiteral("+ .x.ai"),
        };
    } else if (id == QLatin1String("all_vpn")) {
        rules = {
            QStringLiteral("- LAN"),
            QStringLiteral("- Localhost"),
            QStringLiteral("- geoip:private"),
            QStringLiteral("- geosite:private"),
        };
    } else {
        return;
    }

    for (const QString& raw : extraRules) {
        const QString r = raw.trimmed();
        if (!r.isEmpty() && !rules.contains(r)) {
            rules.append(r);
        }
    }

    updateSetting(QStringLiteral("xray/rules"), QVariant(rules));
    emit toastMessage(
        QStringLiteral("Routing"),
        m_ru ? QStringLiteral("Пресет маршрутизации применён (%1 правил).").arg(rules.size())
             : QStringLiteral("Routing preset applied (%1 rules).").arg(rules.size()),
        false);
}

void PortmasterBackend::refreshScenarios() {
    if (m_demoMode) {
        if (m_scenariosList.isEmpty()) {
            m_scenariosList = {
                QVariantMap{{QStringLiteral("id"), QStringLiteral("balanced")}, {QStringLiteral("nameEn"), QStringLiteral("Balanced")}, {QStringLiteral("nameRu"), QStringLiteral("Обычный")}, {QStringLiteral("active"), true}},
                QVariantMap{{QStringLiteral("id"), QStringLiteral("gaming")}, {QStringLiteral("nameEn"), QStringLiteral("Gaming")}, {QStringLiteral("nameRu"), QStringLiteral("Игры")}, {QStringLiteral("active"), false}},
                QVariantMap{{QStringLiteral("id"), QStringLiteral("privacy")}, {QStringLiteral("nameEn"), QStringLiteral("Privacy")}, {QStringLiteral("nameRu"), QStringLiteral("Приватность")}, {QStringLiteral("active"), false}},
                QVariantMap{{QStringLiteral("id"), QStringLiteral("public_wifi")}, {QStringLiteral("nameEn"), QStringLiteral("Public Wi-Fi")}, {QStringLiteral("nameRu"), QStringLiteral("Публичный Wi-Fi")}, {QStringLiteral("active"), false}},
            };
            emit scenariosChanged();
        }
        return;
    }
    m_api->httpGet(QStringLiteral("/api/v1/scenarios"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) {
            const QJsonArray arr = QJsonDocument::fromJson(body).object().value(QStringLiteral("scenarios")).toArray();
            QVariantList out;
            for (const auto& v : arr) {
                if (v.isObject()) out.append(v.toObject().toVariantMap());
            }
            m_scenariosList = std::move(out);
            emit scenariosChanged();
        }
    });
}

void PortmasterBackend::applyScenario(const QString& id) {
    if (m_demoMode) {
        for (int i = 0; i < m_scenariosList.size(); ++i) {
            QVariantMap m = m_scenariosList[i].toMap();
            m.insert(QStringLiteral("active"), m.value(QStringLiteral("id")).toString() == id);
            m_scenariosList[i] = m;
        }
        emit scenariosChanged();
        emit toastMessage(QStringLiteral("Scenario"), id, false);
        return;
    }
    const QByteArray payload = QJsonDocument(QJsonObject{{QStringLiteral("id"), id}}).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/scenarios/apply"), payload, QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                const QJsonArray arr = QJsonDocument::fromJson(resp).object().value(QStringLiteral("scenarios")).toArray();
                QVariantList out;
                for (const auto& v : arr) {
                    if (v.isObject()) out.append(v.toObject().toVariantMap());
                }
                m_scenariosList = std::move(out);
                emit scenariosChanged();
                emit toastMessage(QStringLiteral("Scenario"),
                    m_ru ? QStringLiteral("Сценарий применён.") : QStringLiteral("Scenario applied."),
                    false);
                refreshHttpData();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Scenario"), msg.isEmpty() ? QStringLiteral("Failed") : msg, true);
            }
        });
}

void PortmasterBackend::runSelfTest() {
    if (m_selfTestBusy) return;
    m_selfTestBusy = true;
    emit selfTestChanged();
    if (m_demoMode) {
        m_selfTestReportMap = QVariantMap{
            {QStringLiteral("grade"), QStringLiteral("protected")},
            {QStringLiteral("externalIp"), QStringLiteral("198.51.100.10")},
            {QStringLiteral("countryCode"), QStringLiteral("DE")},
            {QStringLiteral("encryptedDns"), true},
            {QStringLiteral("youtubeOk"), true},
            {QStringLiteral("youtubeMs"), 118},
            {QStringLiteral("discordOk"), true},
            {QStringLiteral("discordMs"), 142},
        };
        m_selfTestBusy = false;
        emit selfTestChanged();
        return;
    }
    m_api->httpGet(QStringLiteral("/api/v1/diagnostics/self-test"), [this](int code, const QByteArray& body, const QString& netErr) {
        m_selfTestBusy = false;
        if (code == 200) {
            m_selfTestReportMap = QJsonDocument::fromJson(body).object().toVariantMap();
        } else {
            const QString msg = extractApiErrorMsg(body, netErr);
            emit toastMessage(QStringLiteral("Self-Test"), msg.isEmpty() ? QStringLiteral("Failed") : msg, true);
        }
        emit selfTestChanged();
    });
}

void PortmasterBackend::exportFullBackup() {
    if (m_demoMode) {
        m_modalTitle = m_ru ? QStringLiteral("Полный бэкап (демо)") : QStringLiteral("Full Backup (demo)");
        m_modalBody = QStringLiteral("{\"version\":1,\"exportedAt\":0,\"profiles\":[],\"xray\":[],\"zapret\":[]}");
        emit modalChanged();
        return;
    }
    m_api->httpGet(QStringLiteral("/api/v1/backup/export"), [this](int code, const QByteArray& body, const QString& netErr) {
        if (code == 200) {
            m_modalTitle = m_ru ? QStringLiteral("Полный бэкап Portmaster (JSON)") : QStringLiteral("Full Portmaster Backup (JSON)");
            m_modalBody = QString::fromUtf8(body);
            emit modalChanged();
        } else {
            const QString msg = extractApiErrorMsg(body, netErr);
            emit toastMessage(QStringLiteral("Backup"), msg.isEmpty() ? QStringLiteral("Export failed") : msg, true);
        }
    });
}

void PortmasterBackend::importFullBackup(const QString& json) {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Backup"), QStringLiteral("Imported (demo)."), false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/backup/import"), json.toUtf8(), QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                emit toastMessage(QStringLiteral("Backup"),
                    m_ru ? QStringLiteral("Полный бэкап восстановлен.") : QStringLiteral("Full backup restored."),
                    false);
                refreshHttpData();
                refreshScenarios();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Backup"), msg.isEmpty() ? QStringLiteral("Import failed") : msg, true);
            }
        });
}

void PortmasterBackend::answerPromptWithRoute(const QString& promptId, const QString& appId, const QString& route) {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Prompt"), route, false);
        return;
    }
    const QJsonObject body{
        {QStringLiteral("promptId"), promptId},
        {QStringLiteral("appId"), appId},
        {QStringLiteral("route"), route},
    };
    m_api->httpPost(QStringLiteral("/api/v1/prompts/route"),
        QJsonDocument(body).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this, route](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                emit toastMessage(QStringLiteral("Prompt"), route, false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Prompt"), msg.isEmpty() ? QStringLiteral("Failed") : msg, true);
            }
        });
}

void PortmasterBackend::startZapretAutotune(const QString& flavor, bool youtube, bool discord, bool autoApply, const QString& mode, bool quic, bool voice) {
    const QString fl = normalizeZapretFlavor(flavor);
    const QString effMode = mode.trimmed().isEmpty()
        ? (fl == QLatin1String("byedpi") ? QStringLiteral("byebyedpi") : QStringLiteral("presets"))
        : mode.trimmed().toLower();
    if (m_demoMode) {
        m_zapretAutotuneMap = QVariantMap{
            {QStringLiteral("running"), false},
            {QStringLiteral("flavor"), fl},
            {QStringLiteral("mode"), effMode},
            {QStringLiteral("targets"), QStringList{QStringLiteral("youtube"), QStringLiteral("discord")}},
            {QStringLiteral("currentIndex"), 3},
            {QStringLiteral("total"), 3},
            {QStringLiteral("currentProfile"), QStringLiteral("done")},
            {QStringLiteral("bestProfileId"), QStringLiteral("zapret2-youtube-discord-multisplit")},
            {QStringLiteral("results"), QVariantList{
                QVariantMap{{QStringLiteral("profileId"), QStringLiteral("zapret2-youtube-discord-multisplit")}, {QStringLiteral("name"), QStringLiteral("YouTube + Discord (Multisplit + Fake)")}, {QStringLiteral("flavor"), fl}, {QStringLiteral("youtubeOk"), true}, {QStringLiteral("youtubeMs"), 142}, {QStringLiteral("discordOk"), true}, {QStringLiteral("discordMs"), 98}, {QStringLiteral("passedChecks"), 15}, {QStringLiteral("totalChecks"), 15}, {QStringLiteral("successPercent"), 100}, {QStringLiteral("medianMs"), 120}, {QStringLiteral("score"), 999880}},
                QVariantMap{{QStringLiteral("profileId"), QStringLiteral("zapret2-fakedsplit-tls")}, {QStringLiteral("name"), QStringLiteral("TLS Fakedsplit Balanced")}, {QStringLiteral("flavor"), fl}, {QStringLiteral("youtubeOk"), true}, {QStringLiteral("youtubeMs"), 184}, {QStringLiteral("discordOk"), true}, {QStringLiteral("discordMs"), 115}, {QStringLiteral("passedChecks"), 13}, {QStringLiteral("totalChecks"), 15}, {QStringLiteral("successPercent"), 86}, {QStringLiteral("medianMs"), 155}, {QStringLiteral("score"), 859845}},
                QVariantMap{{QStringLiteral("profileId"), QStringLiteral("zapret2-discord-only")}, {QStringLiteral("name"), QStringLiteral("Discord Voice & Media")}, {QStringLiteral("flavor"), fl}, {QStringLiteral("youtubeOk"), false}, {QStringLiteral("discordOk"), true}, {QStringLiteral("discordMs"), 92}, {QStringLiteral("passedChecks"), 7}, {QStringLiteral("totalChecks"), 15}, {QStringLiteral("successPercent"), 46}, {QStringLiteral("medianMs"), 92}, {QStringLiteral("score"), 459908}},
            }},
        };
        emit zapretAutotuneChanged();
        return;
    }
    const QByteArray payload = QJsonDocument(QJsonObject{
        {QStringLiteral("flavor"), fl},
        {QStringLiteral("mode"), effMode},
        {QStringLiteral("youtube"), youtube},
        {QStringLiteral("discord"), discord},
        {QStringLiteral("autoApply"), autoApply},
        {QStringLiteral("quic"), quic},
        {QStringLiteral("voice"), voice},
    }).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/zapret/autotune/start"), payload, QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                m_zapretAutotuneMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                emit zapretAutotuneChanged();
                if (m_zapretTuneTimer && !m_zapretTuneTimer->isActive()) {
                    m_zapretTuneTimer->start();
                }
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Zapret Auto-Tune"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось запустить автоподбор.") : QStringLiteral("Failed to start auto-tune.")) : msg,
                    true);
            }
        });
}

void PortmasterBackend::stopZapretAutotune() {
    // Keep polling until the worker has restored routing and released its slot.
    if (m_demoMode) {
        m_zapretAutotuneMap.insert(QStringLiteral("running"), false);
        emit zapretAutotuneChanged();
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/zapret/autotune/stop"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString&) {
            if (code == 200) {
                m_zapretAutotuneMap = QJsonDocument::fromJson(resp).object().toVariantMap();
                emit zapretAutotuneChanged();
            }
        });
}

void PortmasterBackend::pollZapretAutotune() {
    if (m_demoMode || !m_api->isConnected()) return;
    m_api->httpGet(QStringLiteral("/api/v1/zapret/autotune/status"),
        [this](int code, const QByteArray& resp, const QString&) {
            if (code != 200) return;
            const QVariantMap st = QJsonDocument::fromJson(resp).object().toVariantMap();
            const bool wasRunning = m_zapretAutotuneMap.value(QStringLiteral("running")).toBool();
            const bool nowRunning = st.value(QStringLiteral("running")).toBool();
            m_zapretAutotuneMap = st;
            emit zapretAutotuneChanged();
            if (!nowRunning) {
                if (m_zapretTuneTimer) m_zapretTuneTimer->stop();
                if (wasRunning) {
                    const QString best = st.value(QStringLiteral("bestProfileId")).toString();
                    const QString error = st.value(QStringLiteral("error")).toString();
                    if (!error.isEmpty()) {
                        emit toastMessage(QStringLiteral("Zapret Auto-Tune"), error, true);
                    } else if (!best.isEmpty()) {
                        emit toastMessage(QStringLiteral("Zapret Auto-Tune"),
                            m_ru ? QStringLiteral("Лучшая стратегия: %1").arg(resolveZapretProfileName(m_zapretProfilesList, best))
                                 : QStringLiteral("Best strategy: %1").arg(resolveZapretProfileName(m_zapretProfilesList, best)),
                            false);
                    }
                    m_lastZapretProfilesBytes.clear();
                    refreshHttpData();
                }
            }
        });
}

void PortmasterBackend::updateSetting(const QString& key, const QVariant& val) {
    QJsonObject payload = m_settings.contains(key) ? m_settings.value(key) : QJsonObject{{QStringLiteral("Key"), key}};
    payload.insert(QStringLiteral("Key"), key);
    payload.insert(QStringLiteral("Value"), variantToJsonValue(val));
    m_settings.insert(key, payload);
    rebuildSettingsCache();
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
    if (key.startsWith(QLatin1String("filter/")) || key == QLatin1String("spn/use") || key == QLatin1String("splittun/use")) {
        rebuildAppsCache();
    }
    if (!m_demoMode) m_api->sendPutFrame(QStringLiteral("update"), QStringLiteral("config:") + key, payload);
    if (!m_demoMode && key.startsWith(QLatin1String("zapret/"))) {
        QTimer::singleShot(250, this, &PortmasterBackend::refreshHttpData);
    }
}

void PortmasterBackend::resetSetting(const QString& key) {
    QJsonObject payload = m_settings.contains(key) ? m_settings.value(key) : QJsonObject{{QStringLiteral("Key"), key}};
    payload.insert(QStringLiteral("Key"), key);
    payload.remove(QStringLiteral("Value"));
    m_settings.insert(key, payload);
    rebuildSettingsCache();
    if (!m_selectedProfileKey.isEmpty()) rebuildSelectedAppCache();
    if (key.startsWith(QLatin1String("filter/")) || key == QLatin1String("spn/use") || key == QLatin1String("splittun/use")) {
        rebuildAppsCache();
    }
    if (!m_demoMode) m_api->sendPutFrame(QStringLiteral("update"), QStringLiteral("config:") + key, payload);
    if (!m_demoMode && key.startsWith(QLatin1String("zapret/"))) {
        QTimer::singleShot(250, this, &PortmasterBackend::refreshHttpData);
    }
}

void PortmasterBackend::applyPreset(const QString& key, const QStringList& values, bool append) {
    updateSetting(key, mergePresetValues(effectiveValue(key).toArray(), values, append));
}

void PortmasterBackend::moveSettingArrayItem(const QString& key, int index, int delta) {
    updateSetting(key, moveArrayElement(effectiveValue(key).toArray(), index, delta));
}

void PortmasterBackend::moveAppArrayItem(const QString& scopedKey, const QString& cfgKey, int index, int delta) {
    if (!m_profiles.contains(scopedKey) || cfgKey.isEmpty()) return;
    const QJsonObject cfg = m_profiles.value(scopedKey).value(QStringLiteral("Config")).toObject();
    QJsonValue baseVal = readProfileCfg(cfg, cfgKey);
    if (baseVal.isUndefined() || baseVal.isNull()) baseVal = effectiveValue(cfgKey);
    setAppSetting(scopedKey, cfgKey, moveArrayElement(baseVal.toArray(), index, delta));
}

void PortmasterBackend::switchUiFlavor(const QString& flavorId) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("flavor"), flavorId}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/ui/flavor"), body, QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString&) {
        if (code == 200) {
            m_uiReportMap = QJsonDocument::fromJson(resp).object().toVariantMap();
            emit uiReportChanged();
            updateTrayMenu();
        }
    });
}

void PortmasterBackend::installUiFlavor(const QString& flavorId) {
    if (m_uiBusy) return;
    m_uiBusy = true;
    emit uiReportChanged();
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("flavor"), flavorId}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/ui/install"), body, QStringLiteral("application/json"), [this, flavorId](int code, const QByteArray& resp, const QString&) {
        m_uiBusy = false;
        if (code == 200) {
            m_uiReportMap = QJsonDocument::fromJson(resp).object().toVariantMap();
            emit toastMessage(QStringLiteral("UI"), m_ru ? (flavorId + QStringLiteral(" установлен.")) : (flavorId + QStringLiteral(" installed.")), false);
            updateTrayMenu();
        } else {
            const QString msg = QString::fromUtf8(resp).trimmed();
            emit toastMessage(QStringLiteral("UI"),
                msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка скачивания UI") : QStringLiteral("Failed to download UI")) : msg,
                true);
        }
        emit uiReportChanged();
    });
}

void PortmasterBackend::uninstallUiFlavor(const QString& flavorId) {
    if (m_uiBusy) return;
    m_uiBusy = true;
    emit uiReportChanged();
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("flavor"), flavorId}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/ui/uninstall"), body, QStringLiteral("application/json"), [this, flavorId](int code, const QByteArray& resp, const QString&) {
        m_uiBusy = false;
        if (code == 200) {
            m_uiReportMap = QJsonDocument::fromJson(resp).object().toVariantMap();
            emit toastMessage(QStringLiteral("UI"), m_ru ? (flavorId + QStringLiteral(" удалён.")) : (flavorId + QStringLiteral(" uninstalled.")), false);
            updateTrayMenu();
        } else {
            const QString msg = QString::fromUtf8(resp).trimmed();
            emit toastMessage(QStringLiteral("UI"),
                msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка удаления UI") : QStringLiteral("Failed to uninstall UI")) : msg,
                true);
        }
        emit uiReportChanged();
    });
}

void PortmasterBackend::refreshAdminLock() {
    m_api->httpGet(QStringLiteral("/api/v1/auth/status"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200 && body != m_lastAdminLockBytes) {
            m_lastAdminLockBytes = body;
            m_adminLock = QJsonDocument::fromJson(body).object().toVariantMap();
            emit adminLockChanged();
        }
    });
}

void PortmasterBackend::unlockAdmin(const QString& password) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("password"), password}}).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/auth/unlock"), body, QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString&) {
        QJsonObject obj = QJsonDocument::fromJson(resp).object();
        if (code == 200) {
            m_api->setAdminToken(obj.value(QStringLiteral("token")).toString());
            refreshAdminLock();
            emit toastMessage(QStringLiteral("Admin Lock"), m_ru ? QStringLiteral("Разблокировано (сессия 1 ч).") : QStringLiteral("Unlocked for session."), false);
        } else {
            emit toastMessage(QStringLiteral("Admin Lock"), obj.value(QStringLiteral("error")).toString(m_ru ? QStringLiteral("Неверный пароль") : QStringLiteral("Incorrect password")), true);
        }
    });
}

void PortmasterBackend::lockAdmin() {
    m_api->setAdminToken(QString());
    m_api->httpPost(QStringLiteral("/api/v1/auth/lock"), "{}", QStringLiteral("application/json"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) {
            m_lastAdminLockBytes = body;
            m_adminLock = QJsonDocument::fromJson(body).object().toVariantMap();
            emit adminLockChanged();
        } else {
            refreshAdminLock();
        }
    });
}

void PortmasterBackend::configureAdminLock(const QVariantMap& payload) {
    QByteArray body = QJsonDocument(QJsonObject::fromVariantMap(payload)).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/auth/set-password"), body, QStringLiteral("application/json"), [this](int code, const QByteArray& resp, const QString&) {
        QJsonObject obj = QJsonDocument::fromJson(resp).object();
        if (code == 200) {
            const QString tok = obj.value(QStringLiteral("token")).toString();
            m_api->setAdminToken(tok);
            m_lastAdminLockBytes.clear();
            m_adminLock = obj.toVariantMap();
            emit adminLockChanged();
            emit toastMessage(QStringLiteral("Admin Lock"),
                obj.value(QStringLiteral("passwordSet")).toBool()
                    ? (m_ru ? QStringLiteral("Пароль администратора сохранён.") : QStringLiteral("Admin password saved."))
                    : (m_ru ? QStringLiteral("Пароль администратора снят.") : QStringLiteral("Admin password removed.")),
                false);
        } else {
            emit toastMessage(QStringLiteral("Admin Lock"), obj.value(QStringLiteral("error")).toString(QString::fromUtf8(resp)), true);
        }
    });
}

void PortmasterBackend::setKeepApiPortOpen(bool keep) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("keepOpen"), keep}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/core/api-port"), body, QStringLiteral("application/json"), [this](int, const QByteArray&, const QString&) {
        m_uiPollTick = 0;
        QTimer::singleShot(450, this, &PortmasterBackend::refreshHttpData);
    });
}

void PortmasterBackend::setHwAccel(bool enabled) {
    if (m_hwAccel == enabled) return;
    m_hwAccel = enabled;
    QSettings qs(QStringLiteral("portmaster"), QStringLiteral("qt-ui"));
    qs.setValue(QStringLiteral("hwAccel"), m_hwAccel);
    emit uiReportChanged();
    emit toastMessage(
        m_ru ? QStringLiteral("Аппаратное ускорение") : QStringLiteral("Hardware Acceleration"),
        m_ru ? QStringLiteral("Настройка сохранена. Перезапустите Qt UI, чтобы применить режим рендеринга.")
             : QStringLiteral("Setting saved. Restart Qt UI to apply the graphics backend change."),
        false);
}

void PortmasterBackend::exportSettings() {
    if (m_demoMode) return;
    m_api->httpGet(QStringLiteral("/api/v1/sync/settings/export?from=core:config/global"), [this](int code, const QByteArray& body, const QString&) {
        if (code == 200) {
            m_modalTitle = m_ru ? QStringLiteral("Экспорт глобальных настроек") : QStringLiteral("Export Global Settings");
            m_modalBody = QString::fromUtf8(body);
            emit modalChanged();
        }
    });
}

void PortmasterBackend::importSettings(const QString& rawPayload) {
    m_api->httpPost(QStringLiteral("/api/v1/sync/settings/import?to=core:config/global"), rawPayload.toUtf8(), QStringLiteral("text/plain"), nullptr);
}

void PortmasterBackend::closeModal() {
    m_modalTitle.clear();
    m_modalBody.clear();
    emit modalChanged();
}

void PortmasterBackend::resolvePrompt(const QString& promptId, bool allow) {
    QJsonObject payload{{QStringLiteral("EventID"), promptId}, {QStringLiteral("SelectedActionID"), allow ? QStringLiteral("allow-domain-all") : QStringLiteral("block-domain-all")}};
    m_api->sendPutFrame(QStringLiteral("update"), QStringLiteral("notifications:all/") + promptId, payload);
}

void PortmasterBackend::resolveAllPrompts(bool allow) {
    for (const auto& pv : m_promptsCache) {
        resolvePrompt(pv.toMap().value(QStringLiteral("id")).toString(), allow);
    }
}

void PortmasterBackend::clearNotifications() {
    for (const auto& av : m_alertsCache) {
        m_api->sendDeleteFrame(QStringLiteral("notifications:all/") + av.toMap().value(QStringLiteral("id")).toString());
    }
}

void PortmasterBackend::pauseProtection(int minutes, bool vpnOnly) {
    QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("duration"), minutes * 60}, {QStringLiteral("only"), vpnOnly ? QStringLiteral("spn") : QStringLiteral("")}}).toJson();
    m_api->httpPost(QStringLiteral("/api/v1/control/pause"), body, QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::resumeProtection() {
    m_api->httpPost(QStringLiteral("/api/v1/control/resume"), "{}", QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::clearDnsCache() {
    m_api->httpPost(QStringLiteral("/api/v1/dns/clear"), "{}", QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::testDnsServers(const QString& domain) {
    QString target = domain.trimmed();
    if (target.isEmpty()) target = QStringLiteral("google.com");

    if (m_demoMode) {
        m_dnsTestRunning = false;
        m_dnsTestResults = QVariantList{
            QVariantMap{
                {QStringLiteral("name"), QStringLiteral("Cloudflare")},
                {QStringLiteral("protocol"), QStringLiteral("DOT")},
                {QStringLiteral("url"), QStringLiteral("dot://cloudflare-dns.com?ip=1.1.1.2")},
                {QStringLiteral("ok"), true},
                {QStringLiteral("latencyMs"), 18},
                {QStringLiteral("ips"), QStringList{QStringLiteral("142.250.74.46")}},
                {QStringLiteral("error"), QString()},
            },
            QVariantMap{
                {QStringLiteral("name"), QStringLiteral("AdGuard")},
                {QStringLiteral("protocol"), QStringLiteral("DOQ")},
                {QStringLiteral("url"), QStringLiteral("doq://dns.adguard-dns.com?ip=94.140.14.14")},
                {QStringLiteral("ok"), true},
                {QStringLiteral("latencyMs"), 29},
                {QStringLiteral("ips"), QStringList{QStringLiteral("142.250.74.46")}},
                {QStringLiteral("error"), QString()},
            },
        };
        emit dnsTestChanged();
        return;
    }

    m_dnsTestRunning = true;
    emit dnsTestChanged();
    const QByteArray body = QJsonDocument(QJsonObject{{QStringLiteral("domain"), target}}).toJson(QJsonDocument::Compact);
    m_api->httpPost(QStringLiteral("/api/v1/dns/test"), body, QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& err) {
            m_dnsTestRunning = false;
            if (code == 200) {
                const QJsonArray arr = QJsonDocument::fromJson(resp).object().value(QStringLiteral("results")).toArray();
                QVariantList out;
                for (const auto& v : arr) {
                    out.append(v.toObject().toVariantMap());
                }
                m_dnsTestResults = out;
            } else {
                emit toastMessage(QStringLiteral("DNS"),
                    m_ru ? QStringLiteral("Не удалось проверить DNS: %1").arg(err) : QStringLiteral("DNS check failed: %1").arg(err),
                    true);
            }
            emit dnsTestChanged();
        });
}

void PortmasterBackend::checkUpdates() {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Portmaster"),
            m_ru ? QStringLiteral("Проверка обновлений запущена (демо).") : QStringLiteral("Update check triggered (demo)."),
            false);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/updates/check"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                emit toastMessage(QStringLiteral("Portmaster"),
                    m_ru ? QStringLiteral("Проверка обновлений запущена. Если выйдет новая версия — появится уведомление.")
                         : QStringLiteral("Update check started. A notification will appear if a new release is available."),
                    false);
                fetchXrayUpdates(true);
                fetchZapretUpdates(true);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Portmaster"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось проверить обновления.") : QStringLiteral("Update check failed.")) : msg,
                    true);
            }
        });
}

QString PortmasterBackend::updateCommand() const {
#ifdef Q_OS_WIN
    return QStringLiteral("irm https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.ps1 | iex");
#else
    return QStringLiteral("curl -fsSL https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.sh | sudo bash");
#endif
}

void PortmasterBackend::copyUpdateCommand() {
    if (auto* cb = QGuiApplication::clipboard()) {
        cb->setText(updateCommand());
    }
    emit toastMessage(QStringLiteral("Portmaster"),
        m_ru ? QStringLiteral("Команда обновления скопирована в буфер обмена.")
             : QStringLiteral("Update command copied to clipboard."),
        false);
}

void PortmasterBackend::runSelfUpdate() {
    if (m_demoMode) {
        emit toastMessage(QStringLiteral("Portmaster"),
            m_ru ? QStringLiteral("Самообновление недоступно в демо-режиме.") : QStringLiteral("Self-update is unavailable in demo mode."),
            true);
        return;
    }
    m_api->httpPost(QStringLiteral("/api/v1/updates/self-update"), "{}", QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            if (code == 200) {
                emit toastMessage(QStringLiteral("Portmaster"),
                    m_ru ? QStringLiteral("Обновление запущено в фоне! Сервис перезапустится автоматически.")
                         : QStringLiteral("Update started in background! Service will restart automatically."),
                    false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Portmaster"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Не удалось запустить обновление.") : QStringLiteral("Failed to start update.")) : msg,
                    true);
            }
        });
}

void PortmasterBackend::previewStaleProfiles(int staleDays, bool missingExe, bool keepCustom) {
    if (m_demoMode || m_cleanupBusy) return;
    m_cleanupBusy = true;
    emit cleanupChanged();
    const QJsonObject payload{
        {QStringLiteral("dryRun"), true},
        {QStringLiteral("staleDays"), qMax(0, staleDays)},
        {QStringLiteral("missingExecutable"), missingExe},
        {QStringLiteral("keepWithCustomRules"), keepCustom},
    };
    m_api->httpPost(QStringLiteral("/api/v1/profiles/cleanup"),
        QJsonDocument(payload).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            m_cleanupBusy = false;
            if (code == 200) {
                m_cleanupPreview = QJsonDocument::fromJson(resp).object().toVariantMap();
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Portmaster"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка сканирования профилей.") : QStringLiteral("Profile scan failed.")) : msg,
                    true);
            }
            emit cleanupChanged();
        });
}

void PortmasterBackend::cleanupStaleProfiles(int staleDays, bool missingExe, bool keepCustom) {
    if (m_demoMode || m_cleanupBusy) return;
    m_cleanupBusy = true;
    emit cleanupChanged();
    const QJsonObject payload{
        {QStringLiteral("dryRun"), false},
        {QStringLiteral("staleDays"), qMax(0, staleDays)},
        {QStringLiteral("missingExecutable"), missingExe},
        {QStringLiteral("keepWithCustomRules"), keepCustom},
    };
    m_api->httpPost(QStringLiteral("/api/v1/profiles/cleanup"),
        QJsonDocument(payload).toJson(QJsonDocument::Compact),
        QStringLiteral("application/json"),
        [this](int code, const QByteArray& resp, const QString& netErr) {
            m_cleanupBusy = false;
            if (code == 200) {
                const QVariantMap res = QJsonDocument::fromJson(resp).object().toVariantMap();
                m_cleanupPreview = res;
                const int delCount = res.value(QStringLiteral("deleted")).toInt();
                emit toastMessage(QStringLiteral("Portmaster"),
                    m_ru ? QStringLiteral("Удалено устаревших профилей: %1").arg(delCount)
                         : QStringLiteral("Deleted %1 stale profiles").arg(delCount),
                    false);
            } else {
                const QString msg = extractApiErrorMsg(resp, netErr);
                emit toastMessage(QStringLiteral("Portmaster"),
                    msg.isEmpty() ? (m_ru ? QStringLiteral("Ошибка очистки профилей.") : QStringLiteral("Profile cleanup failed.")) : msg,
                    true);
            }
            emit cleanupChanged();
        });
}

void PortmasterBackend::restartCore() {
    m_api->httpPost(QStringLiteral("/api/v1/core/restart"), "{}", QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::shutdownCore() {
    m_api->httpPost(QStringLiteral("/api/v1/core/shutdown"), "{}", QStringLiteral("application/json"), nullptr);
}

void PortmasterBackend::quitApp() {
    qApp->quit();
}

void PortmasterBackend::enableDemoMode() {
    if (m_demoMode) return;
    m_demoMode = true;
    loadDemoData();
    emit connectionChanged();
}

void PortmasterBackend::openDemoNodeEditor(const QString& nodeId) {
    QVariantMap found;
    for (const QVariant& nv : m_xrayNodesList) {
        const QVariantMap m = nv.toMap();
        if (m.value(QStringLiteral("id")).toString() == nodeId || (nodeId.isEmpty() && found.isEmpty())) {
            found = m;
            if (!nodeId.isEmpty()) break;
        }
    }
    if (found.isEmpty()) return;
    const QString proto = found.value(QStringLiteral("protocol"), QStringLiteral("vless")).toString();
    m_editingNode = QVariantMap{
        {QStringLiteral("id"), found.value(QStringLiteral("id"))},
        {QStringLiteral("name"), found.value(QStringLiteral("name"))},
        {QStringLiteral("protocol"), proto},
        {QStringLiteral("address"), QStringLiteral("203.0.113.10")},
        {QStringLiteral("port"), 443},
        {QStringLiteral("uuid"), QStringLiteral("00000000-0000-4000-8000-000000000001")},
        {QStringLiteral("password"), QString()},
        {QStringLiteral("method"), QStringLiteral("chacha20-ietf-poly1305")},
        {QStringLiteral("encryption"), QStringLiteral("none")},
        {QStringLiteral("security"), QStringLiteral("reality")},
        {QStringLiteral("network"), QStringLiteral("xhttp")},
        {QStringLiteral("sni"), QStringLiteral("cdn.example.org")},
        {QStringLiteral("host"), QStringLiteral("edge.example.org")},
        {QStringLiteral("path"), QStringLiteral("/xhttp-stream")},
        {QStringLiteral("flow"), QStringLiteral("xtls-rprx-vision")},
        {QStringLiteral("serviceName"), QStringLiteral("tunnel.rpc")},
        {QStringLiteral("headerType"), QStringLiteral("none")},
        {QStringLiteral("xhttpMode"), QStringLiteral("packet-up")},
        {QStringLiteral("xhttpExtra"), QStringLiteral("{\"noGRPCHeader\":false,\"scMaxEachPostBytes\":1000000}")},
        {QStringLiteral("grpcMultiMode"), false},
        {QStringLiteral("grpcAuthority"), QString()},
        {QStringLiteral("kcpSeed"), QString()},
        {QStringLiteral("wsHeartbeatPeriod"), 15},
        {QStringLiteral("fingerprint"), QStringLiteral("chrome")},
        {QStringLiteral("alpn"), QStringList{QStringLiteral("h2"), QStringLiteral("http/1.1")}},
        {QStringLiteral("realityPublicKey"), QStringLiteral("DemoPublicKey00000000000000000000000000000000")},
        {QStringLiteral("realityShortId"), QStringLiteral("0123abcd")},
        {QStringLiteral("realitySpiderX"), QStringLiteral("/")},
        {QStringLiteral("pinnedPeerCert"), QString()},
        {QStringLiteral("verifyPeerCertByName"), QString()},
        {QStringLiteral("echConfigList"), QString()},
        {QStringLiteral("muxEnabled"), false},
        {QStringLiteral("muxConcurrency"), 8},
        {QStringLiteral("fragmentEnabled"), true},
        {QStringLiteral("tcpFastOpen"), true},
        {QStringLiteral("tcpKeepAliveInterval"), 30},
        {QStringLiteral("headers"), QVariantMap{{QStringLiteral("User-Agent"), QStringLiteral("Mozilla/5.0")}}},
        {QStringLiteral("plugin"), QString()},
        {QStringLiteral("pluginOpts"), QString()},
        {QStringLiteral("hyObfs"), QStringLiteral("salamander")},
        {QStringLiteral("hyObfsPassword"), QStringLiteral("demo-obfs-key")},
        {QStringLiteral("hyPin"), QString()},
        {QStringLiteral("hyMport"), QStringLiteral("20000-30000")},
        {QStringLiteral("wgPublicKey"), QString()},
        {QStringLiteral("wgPreSharedKey"), QString()},
        {QStringLiteral("wgAddresses"), QStringList{QStringLiteral("10.0.0.2/32")}},
        {QStringLiteral("wgDns"), QStringList{QStringLiteral("1.1.1.1")}},
        {QStringLiteral("wgMtu"), 1420},
        {QStringLiteral("wgKeepAlive"), 25},
        {QStringLiteral("wgJc"), 0},
        {QStringLiteral("wgJmin"), 0},
        {QStringLiteral("wgJmax"), 0},
        {QStringLiteral("wgS1"), 0},
        {QStringLiteral("wgS2"), 0},
        {QStringLiteral("wgS3"), 0},
        {QStringLiteral("wgS4"), 0},
        {QStringLiteral("wgH1"), QString()},
        {QStringLiteral("wgH2"), QString()},
        {QStringLiteral("wgH3"), QString()},
        {QStringLiteral("wgH4"), QString()},
        {QStringLiteral("wgI1"), QString()},
        {QStringLiteral("wgI2"), QString()},
        {QStringLiteral("wgI3"), QString()},
        {QStringLiteral("wgI4"), QString()},
        {QStringLiteral("wgI5"), QString()},
        {QStringLiteral("rulePreset"), QStringLiteral("split_ru")},
        {QStringLiteral("routingRules"), QStringList{
            QStringLiteral("direct:geosite:private"),
            QStringLiteral("direct:geoip:private"),
            QStringLiteral("block:geosite:category-ads-all"),
            QStringLiteral("tunnel:example.org"),
        }},
    };
    emit editingNodeChanged();
}

void PortmasterBackend::loadDemoData() {
    m_demoMode = true;
    m_historyLoaded = true;
    m_historyFetching = false;
    fetchWorldMap();

    m_settings.clear();
    auto addSetting = [this](const QString& key, const QString& name, const QString& desc, const QString& cat,
                             int order, int optType, int expertise, const QJsonValue& defVal, const QJsonValue& val,
                             bool perApp, const QJsonArray& choices = {}) {
        QJsonObject s{
            {QStringLiteral("Key"), key},
            {QStringLiteral("Name"), name},
            {QStringLiteral("Description"), desc},
            {QStringLiteral("OptType"), optType},
            {QStringLiteral("ExpertiseLevel"), expertise},
            {QStringLiteral("DefaultValue"), defVal},
            {QStringLiteral("Annotations"), QJsonObject{
                {QStringLiteral("safing/portbase:ui:order"), order},
                {QStringLiteral("safing/portbase:ui:category"), cat},
                {QStringLiteral("safing/portmaster:settable-per-app"), perApp},
            }},
        };
        if (!val.isUndefined() && !val.isNull()) s.insert(QStringLiteral("Value"), val);
        if (!choices.isEmpty()) s.insert(QStringLiteral("PossibleValues"), choices);
        m_settings.insert(key, s);
    };

    // OptType: 1=String, 2=StringArray, 3=Int, 4=Bool
    addSetting(QStringLiteral("filter/defaultAction"), QStringLiteral("Default Action"), QStringLiteral("Default action for unhandled network connections."), QStringLiteral("Filter"), 10, 1, 0, QStringLiteral("permit"), QStringLiteral("permit"), true,
               QJsonArray{QJsonObject{{QStringLiteral("Name"), QStringLiteral("Allow")}, {QStringLiteral("Value"), QStringLiteral("permit")}},
                          QJsonObject{{QStringLiteral("Name"), QStringLiteral("Block")}, {QStringLiteral("Value"), QStringLiteral("block")}}});
    addSetting(QStringLiteral("filter/blockInternet"), QStringLiteral("Block Internet"), QStringLiteral("Block outgoing Internet access globally or per app."), QStringLiteral("Filter"), 20, 4, 0, false, false, true);
    addSetting(QStringLiteral("filter/blockLAN"), QStringLiteral("Block LAN"), QStringLiteral("Block local area network traffic."), QStringLiteral("Filter"), 30, 4, 0, false, false, true);
    addSetting(QStringLiteral("filter/blockP2P"), QStringLiteral("Block P2P"), QStringLiteral("Block peer-to-peer connections."), QStringLiteral("Filter"), 40, 4, 0, false, false, true);
    addSetting(QStringLiteral("filter/blockInbound"), QStringLiteral("Block Inbound"), QStringLiteral("Block incoming unsolicited traffic."), QStringLiteral("Filter"), 50, 4, 0, true, true, true);
    addSetting(QStringLiteral("filter/lists"), QStringLiteral("Filter Lists"), QStringLiteral("Enabled threat and tracker blocklists."), QStringLiteral("Filter"), 60, 2, 1, QJsonArray{QStringLiteral("TRAC"), QStringLiteral("MAL"), QStringLiteral("BAD")}, QJsonArray{QStringLiteral("TRAC"), QStringLiteral("MAL")}, true);
    addSetting(QStringLiteral("spn/enable"), QStringLiteral("Enable Xray Tunnel"), QStringLiteral("Route selected or all internet traffic through Xray."), QStringLiteral("Tunnel"), 10, 4, 0, false, true, false);
    addSetting(QStringLiteral("spn/use"), QStringLiteral("Use Xray Routing"), QStringLiteral("Send traffic through active proxy tunnel by default."), QStringLiteral("Tunnel"), 20, 4, 0, false, true, true);
    addSetting(QStringLiteral("splittun/use"), QStringLiteral("Split Tunneling"), QStringLiteral("Allow bypassing tunnel for direct apps or routes."), QStringLiteral("Tunnel"), 30, 4, 1, true, true, true);
    addSetting(QStringLiteral("dns/nameservers"), QStringLiteral("DNS Servers"), QStringLiteral("Configured encrypted DNS upstream resolvers."), QStringLiteral("DNS"), 10, 2, 0, QJsonArray{QStringLiteral("dot://dns.quad9.net")}, QJsonArray{QStringLiteral("dot://dns.quad9.net"), QStringLiteral("doh://cloudflare-dns.com/dns-query")}, true);
    addSetting(QStringLiteral("core/locale"), QStringLiteral("Language"), QStringLiteral("Interface language."), QStringLiteral("General"), 5, 1, 0, QStringLiteral("en"), QStringLiteral("en"), false);
    addSetting(QStringLiteral("xray/rules"), QStringLiteral("Global Xray Rules"), QStringLiteral("Custom global routing directives for Xray."), QStringLiteral("Xray"), 40, 2, 1, QJsonArray{}, QJsonArray{QStringLiteral("direct:geosite:private"), QStringLiteral("block:geosite:category-ads-all")}, false);

    m_profiles.clear();
    struct DemoApp { const char* id; const char* name; const char* path; bool vpn; bool blkNet; bool internal; };
    const DemoApp demoApps[] = {
        {"browser-demo",    "Firefox Demo",      "/usr/lib/firefox/firefox",         true,  false, false},
        {"code-studio",     "Code Studio",       "/usr/bin/code-studio",             false, false, false},
        {"cloud-sync",      "Cloud Sync Client", "/usr/bin/cloud-sync",              true,  false, false},
        {"media-player",    "Media Streamer",    "/usr/bin/media-streamer",          false, false, false},
        {"terminal-ssh",    "Terminal Client",   "/usr/bin/terminal-client",         true,  false, false},
        {"package-updater", "System Updater",    "/usr/libexec/system-updater",      false, false, true},
    };
    for (const auto& a : demoApps) {
        const QString id = QString::fromLatin1(a.id);
        const QString key = QStringLiteral("core:profiles/local/") + id;
        QJsonObject cfg{
            {QStringLiteral("spn"), QJsonObject{{QStringLiteral("use"), a.vpn}}},
            {QStringLiteral("filter"), QJsonObject{
                {QStringLiteral("defaultAction"), QStringLiteral("permit")},
                {QStringLiteral("blockInternet"), a.blkNet},
                {QStringLiteral("endpoints"), id == QLatin1String("browser-demo")
                    ? QJsonArray{QStringLiteral("+ .example.org"), QStringLiteral("- .tracker.example")}
                    : QJsonArray{}},
            }},
        };
        m_profiles.insert(key, QJsonObject{
            {QStringLiteral("ID"), id},
            {QStringLiteral("Source"), QStringLiteral("local")},
            {QStringLiteral("Name"), QString::fromLatin1(a.name)},
            {QStringLiteral("LinkedPath"), QString::fromLatin1(a.path)},
            {QStringLiteral("Internal"), a.internal},
            {QStringLiteral("Config"), cfg},
            {QStringLiteral("Fingerprints"), QJsonArray{QStringLiteral("sha256:demo")}},
        });
    }

    m_xrayNodesList = QVariantList{
        QVariantMap{{QStringLiteral("id"), QStringLiteral("nl-01")}, {QStringLiteral("name"), QStringLiteral("Netherlands Amsterdam #1")}, {QStringLiteral("protocol"), QStringLiteral("vless")},       {QStringLiteral("address"), QStringLiteral("203.0.113.10")}, {QStringLiteral("port"), 443}, {QStringLiteral("country"), QStringLiteral("NL")}, {QStringLiteral("latencyMs"), 24},  {QStringLiteral("network"), QStringLiteral("xhttp")}, {QStringLiteral("security"), QStringLiteral("reality")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("de-01")}, {QStringLiteral("name"), QStringLiteral("Germany Frankfurt #2")},   {QStringLiteral("protocol"), QStringLiteral("vless")},       {QStringLiteral("address"), QStringLiteral("203.0.113.11")}, {QStringLiteral("port"), 443}, {QStringLiteral("country"), QStringLiteral("DE")}, {QStringLiteral("latencyMs"), 31},  {QStringLiteral("network"), QStringLiteral("raw")},   {QStringLiteral("security"), QStringLiteral("reality")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("fi-01")}, {QStringLiteral("name"), QStringLiteral("Finland Helsinki #1")},    {QStringLiteral("protocol"), QStringLiteral("hysteria2")},   {QStringLiteral("address"), QStringLiteral("198.51.100.12")}, {QStringLiteral("port"), 8443}, {QStringLiteral("country"), QStringLiteral("FI")}, {QStringLiteral("latencyMs"), 19},  {QStringLiteral("network"), QStringLiteral("raw")},   {QStringLiteral("security"), QStringLiteral("tls")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("ch-01")}, {QStringLiteral("name"), QStringLiteral("Switzerland Zurich #1")},  {QStringLiteral("protocol"), QStringLiteral("trojan")},      {QStringLiteral("address"), QStringLiteral("198.51.100.13")}, {QStringLiteral("port"), 443}, {QStringLiteral("country"), QStringLiteral("CH")}, {QStringLiteral("latencyMs"), 38},  {QStringLiteral("network"), QStringLiteral("grpc")},  {QStringLiteral("security"), QStringLiteral("tls")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("gb-01")}, {QStringLiteral("name"), QStringLiteral("UK London #1")},           {QStringLiteral("protocol"), QStringLiteral("vmess")},       {QStringLiteral("address"), QStringLiteral("203.0.113.14")}, {QStringLiteral("port"), 443}, {QStringLiteral("country"), QStringLiteral("GB")}, {QStringLiteral("latencyMs"), 44},  {QStringLiteral("network"), QStringLiteral("ws")},    {QStringLiteral("security"), QStringLiteral("tls")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("us-01")}, {QStringLiteral("name"), QStringLiteral("USA New York #1")},        {QStringLiteral("protocol"), QStringLiteral("vless")},       {QStringLiteral("address"), QStringLiteral("192.0.2.15")},   {QStringLiteral("port"), 443}, {QStringLiteral("country"), QStringLiteral("US")}, {QStringLiteral("latencyMs"), 96},  {QStringLiteral("network"), QStringLiteral("xhttp")}, {QStringLiteral("security"), QStringLiteral("reality")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("jp-01")}, {QStringLiteral("name"), QStringLiteral("Japan Tokyo #1")},         {QStringLiteral("protocol"), QStringLiteral("shadowsocks")}, {QStringLiteral("address"), QStringLiteral("192.0.2.16")},   {QStringLiteral("port"), 8388},{QStringLiteral("country"), QStringLiteral("JP")}, {QStringLiteral("latencyMs"), 118}, {QStringLiteral("network"), QStringLiteral("raw")},   {QStringLiteral("security"), QStringLiteral("none")}},
        QVariantMap{{QStringLiteral("id"), QStringLiteral("sg-01")}, {QStringLiteral("name"), QStringLiteral("Singapore #1")},           {QStringLiteral("protocol"), QStringLiteral("wireguard")},   {QStringLiteral("address"), QStringLiteral("198.51.100.17")}, {QStringLiteral("port"), 51820},{QStringLiteral("country"), QStringLiteral("SG")}, {QStringLiteral("latencyMs"), 142}, {QStringLiteral("network"), QStringLiteral("raw")},   {QStringLiteral("security"), QStringLiteral("none")}},
    };
    m_xraySubsList = QVariantList{
        QVariantMap{{QStringLiteral("id"), QStringLiteral("sub-demo-1")}, {QStringLiteral("name"), QStringLiteral("Example Edge Cluster")}, {QStringLiteral("url"), QStringLiteral("https://sub.example.org/demo-profile")}, {QStringLiteral("node_count"), 8}, {QStringLiteral("nodeCount"), 8}},
    };
    m_xrayStatusMap = QVariantMap{
        {QStringLiteral("connected"), true},
        {QStringLiteral("activeNodeId"), QStringLiteral("nl-01")},
        {QStringLiteral("nodeName"), QStringLiteral("Netherlands Amsterdam #1")},
        {QStringLiteral("exitCountry"), QStringLiteral("NL")},
        {QStringLiteral("exitIp"), QStringLiteral("203.0.113.10")},
        {QStringLiteral("latencyMs"), 24},
        {QStringLiteral("binaryInstalled"), true},
        {QStringLiteral("geoipAvailable"), true},
        {QStringLiteral("geositeAvailable"), true},
        {QStringLiteral("inboundAddress"), QStringLiteral("127.0.0.1:10808")},
    };
    m_xrayUpdatesMap = QVariantMap{
        {QStringLiteral("checkedAt"), QDateTime::currentSecsSinceEpoch()},
        {QStringLiteral("autoUpdate"), false},
        {QStringLiteral("binary"), QVariantMap{
            {QStringLiteral("installed"), true},
            {QStringLiteral("repo"), QStringLiteral("VLOD-ZDOV/xray-rs")},
            {QStringLiteral("installedTag"), QStringLiteral("v26.11.9.12")},
            {QStringLiteral("latestTag"), QStringLiteral("v26.11.9.12")},
            {QStringLiteral("updateAvailable"), false},
            {QStringLiteral("status"), QStringLiteral("up-to-date")},
        }},
        {QStringLiteral("geodata"), QVariantMap{
            {QStringLiteral("geoip"), QVariantMap{
                {QStringLiteral("installed"), true},
                {QStringLiteral("updateAvailable"), false},
                {QStringLiteral("status"), QStringLiteral("up-to-date")},
            }},
            {QStringLiteral("geosite"), QVariantMap{
                {QStringLiteral("installed"), true},
                {QStringLiteral("updateAvailable"), false},
                {QStringLiteral("status"), QStringLiteral("up-to-date")},
            }},
        }},
    };
    emit xrayUpdatesChanged();
    m_geodataHints = QVariantMap{
        {QStringLiteral("installed"), true},
        {QStringLiteral("geoipCategories"), QStringList{QStringLiteral("private"), QStringLiteral("us"), QStringLiteral("nl"), QStringLiteral("de")}},
        {QStringLiteral("geositeCategories"), QStringList{QStringLiteral("private"), QStringLiteral("category-ads-all"), QStringLiteral("geolocation-!cn")}},
    };
    m_uiReportMap = QVariantMap{
        {QStringLiteral("activeFlavor"), QStringLiteral("qt")},
        {QStringLiteral("hwAccel"), m_hwAccel},
        {QStringLiteral("apiPortListening"), false},
        {QStringLiteral("keepApiPort"), false},
        {QStringLiteral("unixSocketPath"), QStringLiteral("/run/portmaster/api.sock")},
        {QStringLiteral("flavors"), QVariantList{
            QVariantMap{{QStringLiteral("id"), QStringLiteral("qt")},      {QStringLiteral("name"), QStringLiteral("Qt Native UI")},    {QStringLiteral("active"), true},  {QStringLiteral("running"), true},  {QStringLiteral("installed"), true}, {QStringLiteral("liveRamMb"), 42.4}, {QStringLiteral("processCount"), 1}},
            QVariantMap{{QStringLiteral("id"), QStringLiteral("angular")}, {QStringLiteral("name"), QStringLiteral("Tauri / Angular")}, {QStringLiteral("active"), false}, {QStringLiteral("running"), false}, {QStringLiteral("installed"), true}, {QStringLiteral("benchmarkRamMb"), 385.0}},
            QVariantMap{{QStringLiteral("id"), QStringLiteral("web")},     {QStringLiteral("name"), QStringLiteral("Web (:817)")},     {QStringLiteral("active"), false}, {QStringLiteral("running"), false}, {QStringLiteral("installed"), true}, {QStringLiteral("benchmarkRamMb"), 92.0}},
        }},
    };
    m_adminLock = QVariantMap{
        {QStringLiteral("passwordSet"), false},
        {QStringLiteral("locked"), false},
    };

    m_connections.clear();
    m_connSeqById.clear();
    m_liveBwBins.clear();
    m_liveInetBwBins.clear();
    const qint64 now = QDateTime::currentSecsSinceEpoch();
    struct DemoConnSpec {
        const char* prof;
        const char* profName;
        const char* domain;
        const char* ip;
        int port;
        const char* proto;
        const char* cc;
        const char* asOwner;
        const char* scope;
        const char* verdict;
        const char* reason;
        bool tun;
        bool active;
        bool internal;
        qint64 rx;
        qint64 tx;
        int ageSec;
    };
    const DemoConnSpec specs[] = {
        {"local/browser-demo",    "Firefox Demo",      "cdn.example.org",         "198.51.100.14",  443, "TCP", "NL", "Example Transit NL",       "internet", "permit", "Permitted via Xray NL-01",        true,  true,  false, 18425600, 1924100,   4},
        {"local/browser-demo",    "Firefox Demo",      "api.example.com",         "203.0.113.42",   443, "TCP", "DE", "Example Cloud GmbH",       "internet", "permit", "Permitted via Xray DE-01",        true,  true,  false,  4128900,  642120,  11},
        {"local/browser-demo",    "Firefox Demo",      "ads.tracker.example",     "192.0.2.88",     443, "TCP", "US", "Ad Telemetry Network",     "internet", "block",  "Blocked by filter list (TRAC)",   false, false, false,        0,       0,  18},
        {"local/browser-demo",    "Firefox Demo",      "video.example.org",       "198.51.100.91",  443, "UDP", "FI", "Nordic CDN Oy",            "internet", "permit", "Permitted (QUIC HTTP/3)",         true,  true,  false, 42190400, 1280400,  26},
        {"local/code-studio",     "Code Studio",       "git.example.org",         "203.0.113.77",   443, "TCP", "US", "Example Code Hosting",     "internet", "permit", "Direct connection permitted",     false, true,  false,  7854200, 2190400,  34},
        {"local/code-studio",     "Code Studio",       "metrics.example.org",     "192.0.2.120",    443, "TCP", "US", "Telemetry Collector",      "internet", "block",  "Blocked by filter list (TRAC)",   false, false, false,        0,       0,  49},
        {"local/cloud-sync",      "Cloud Sync Client", "sync.example.net",        "198.51.100.203", 443, "TCP", "CH", "Swiss Vault AG",           "internet", "permit", "Permitted via Xray CH-01",        true,  true,  false, 12450100, 5612300,  62},
        {"local/media-player",    "Media Streamer",    "stream.example.org",      "203.0.113.115",  443, "TCP", "GB", "UK Media Delivery",        "internet", "permit", "Direct connection permitted",     false, true,  false, 29310400,  892100,  85},
        {"local/terminal-ssh",    "Terminal Client",   "bastion.example.net",     "198.51.100.55",   22, "TCP", "JP", "Tokyo Edge Transit",       "internet", "permit", "Permitted via Xray JP-01",        true,  true,  false,  1294000,  418200, 105},
        {"local/browser-demo",    "Firefox Demo",      "pixel.tracker.example",   "192.0.2.91",     443, "TCP", "NL", "Analytics Edge",           "internet", "block",  "Blocked by per-app domain rule",  false, false, false,        0,       0, 130},
        {"local/code-studio",     "Code Studio",       "packages.example.org",    "203.0.113.18",   443, "TCP", "SG", "APAC Package Mirror",      "internet", "permit", "Direct connection permitted",     false, false, false,  9842100,  312400, 175},
        {"local/browser-demo",    "Firefox Demo",      "nas.lan",                 "192.168.10.20",  443, "TCP", "",   "",                         "lan",      "permit", "Permitted on local network",      false, true,  false,  3124000,  218000, 210},
        {"local/package-updater", "System Updater",    "updates.example.net",     "198.51.100.64",  443, "TCP", "DE", "Linux Mirror DE",          "internet", "permit", "Permitted (System Service)",      false, false, true,  15820100,  245100, 260},
        {"local/_portmaster",     "Portmaster Core Service", "",                  "9.9.9.9",        443, "TCP", "CH", "Quad9 DoH",                "internet", "permit", "Internal DoH resolver",           false, true,  true,     48200,   19400,  15},
        {"local/code-studio",     "Code Studio",       "localhost",               "127.0.0.1",     8080, "TCP", "",   "",                         "local",    "permit", "Loopback development server",     false, true,  false,   142000,   98400,  22},
    };

    const int nSpecs = static_cast<int>(sizeof(specs) / sizeof(specs[0]));
    for (int repeat = 0; repeat < 4; ++repeat) {
        for (int i = 0; i < nSpecs; ++i) {
            const auto& sp = specs[i];
            ConnRecord rec;
            rec.id = QStringLiteral("demo-%1-%2").arg(repeat).arg(i);
            rec.profile = QString::fromLatin1(sp.prof);
            rec.profileKey = QStringLiteral("core:profiles/") + rec.profile;
            rec.profileName = QString::fromLatin1(sp.profName);
            rec.domain = QString::fromLatin1(sp.domain);
            rec.ip = QString::fromLatin1(sp.ip);
            rec.port = sp.port;
            rec.proto = QString::fromLatin1(sp.proto);
            rec.direction = QStringLiteral("outbound");
            rec.scope = QString::fromLatin1(sp.scope);
            rec.country = QString::fromLatin1(sp.cc);
            rec.asOwner = QString::fromLatin1(sp.asOwner);
            rec.verdict = QString::fromLatin1(sp.verdict);
            rec.reason = QString::fromLatin1(sp.reason);
            rec.connType = qstrcmp(sp.ip, "9.9.9.9") == 0 ? QStringLiteral("ip") : QStringLiteral("domain");
            rec.rx = sp.rx / (repeat + 1);
            rec.tx = sp.tx / (repeat + 1);
            rec.bytesStr = formatBytesStatic(rec.rx + rec.tx);
            rec.startedTs = now - qBound(2, sp.ageSec + repeat * 120, 585);
            rec.tunneled = sp.tun;
            rec.active = (repeat == 0) && sp.active;
            rec.internal = sp.internal;
            rec.session = true;
            ++m_connHeadSeq;
            m_connSeqById.insert(rec.id, m_connHeadSeq);
            m_connections.push_back(std::move(rec));
        }
    }

    std::stable_sort(m_connections.begin(), m_connections.end(), [](const ConnRecord& a, const ConnRecord& b) {
        return a.startedTs > b.startedTs;
    });

    m_connSeqById.clear();
    m_connHeadSeq = static_cast<qint64>(m_connections.size());
    for (size_t i = 0; i < m_connections.size(); ++i) {
        m_connSeqById.insert(m_connections[i].id, m_connHeadSeq - static_cast<qint64>(i));
    }

    m_zapretProfilesList = QVariantList{
        QVariantMap{
            {QStringLiteral("id"), QStringLiteral("zapret2-youtube-discord-multisplit")},
            {QStringLiteral("name"), QStringLiteral("YouTube + Discord (Multisplit + Fake)")},
            {QStringLiteral("flavor"), QStringLiteral("zapret2")},
            {QStringLiteral("description"), QStringLiteral("Balanced Zapret v2 multisplit + fake TLS/QUIC profile for YouTube & Discord")},
            {QStringLiteral("tcpPorts"), QStringLiteral("80,443")},
            {QStringLiteral("udpPorts"), QStringLiteral("443,19294-19344,50000-50100")},
            {QStringLiteral("args"), QStringList{QStringLiteral("--wf-tcp=80,443"), QStringLiteral("--lua-desync=fake:blob=fake_default_tls")}},
            {QStringLiteral("builtin"), true},
        },
        QVariantMap{
            {QStringLiteral("id"), QStringLiteral("zapret2-fakedsplit-tls")},
            {QStringLiteral("name"), QStringLiteral("TLS Fakedsplit Balanced")},
            {QStringLiteral("flavor"), QStringLiteral("zapret2")},
            {QStringLiteral("description"), QStringLiteral("Low-overhead TLS fakedsplit with disorder fallback")},
            {QStringLiteral("tcpPorts"), QStringLiteral("80,443")},
            {QStringLiteral("udpPorts"), QStringLiteral("443")},
            {QStringLiteral("args"), QStringList{QStringLiteral("--lua-desync=fakedsplit:pos=2")}},
            {QStringLiteral("builtin"), true},
        },
        QVariantMap{
            {QStringLiteral("id"), QStringLiteral("zapret2-discord-only")},
            {QStringLiteral("name"), QStringLiteral("Discord Voice & Media")},
            {QStringLiteral("flavor"), QStringLiteral("zapret2")},
            {QStringLiteral("description"), QStringLiteral("Focused Discord WebRTC/QUIC and gateway strategy")},
            {QStringLiteral("tcpPorts"), QStringLiteral("443")},
            {QStringLiteral("udpPorts"), QStringLiteral("443,19294-19344,50000-50100")},
            {QStringLiteral("args"), QStringList{QStringLiteral("--lua-desync=fake:repeats=6")}},
            {QStringLiteral("builtin"), true},
        },
        QVariantMap{
            {QStringLiteral("id"), QStringLiteral("flowseal-general-alt")},
            {QStringLiteral("name"), QStringLiteral("Flowseal ALT")},
            {QStringLiteral("flavor"), QStringLiteral("flowseal")},
            {QStringLiteral("description"), QStringLiteral("Flowseal general (ALT).bat preset")},
            {QStringLiteral("tcpPorts"), QStringLiteral("80,443")},
            {QStringLiteral("udpPorts"), QStringLiteral("443,19294-19344,50000-50100")},
            {QStringLiteral("args"), QStringList{QStringLiteral("--dpi-desync=fake,fakedsplit")}},
            {QStringLiteral("builtin"), false},
            {QStringLiteral("sourceFile"), QStringLiteral("general (ALT).bat")},
        },
    };
    m_zapretStatusMap = QVariantMap{
        {QStringLiteral("enabled"), true},
        {QStringLiteral("running"), true},
        {QStringLiteral("flavor"), QStringLiteral("zapret2")},
        {QStringLiteral("activeProfileId"), QStringLiteral("zapret2-youtube-discord-multisplit")},
        {QStringLiteral("activeProfileName"), QStringLiteral("YouTube + Discord (Multisplit + Fake)")},
        {QStringLiteral("byedpiInstalled"), true},
        {QStringLiteral("byedpiVersion"), QStringLiteral("v0.17.3")},
        {QStringLiteral("zapret2Installed"), true},
        {QStringLiteral("zapret2Version"), QStringLiteral("v0.9.5")},
        {QStringLiteral("flowsealInstalled"), false},
        {QStringLiteral("flowsealVersion"), QStringLiteral("")},
        {QStringLiteral("supportsFlowseal"), true},
        {QStringLiteral("usesWindivert"), false},
        {QStringLiteral("windowsMode"), QStringLiteral("portmaster")},
        {QStringLiteral("firewallPausedByZapret"), false},
        {QStringLiteral("perAppIsolation"), QStringLiteral("nfqueue-connmark")},
        {QStringLiteral("pids"), QVariantList{4128}},
    };
    m_zapretUpdatesMap = QVariantMap{
        {QStringLiteral("checkedAt"), QDateTime::currentSecsSinceEpoch()},
        {QStringLiteral("byedpi"), QVariantMap{
            {QStringLiteral("installed"), true},
            {QStringLiteral("repo"), QStringLiteral("hufrea/byedpi")},
            {QStringLiteral("installedTag"), QStringLiteral("v0.17.3")},
            {QStringLiteral("latestTag"), QStringLiteral("v0.17.3")},
            {QStringLiteral("updateAvailable"), false},
            {QStringLiteral("status"), QStringLiteral("up-to-date")},
        }},
        {QStringLiteral("zapret2"), QVariantMap{
            {QStringLiteral("installed"), true},
            {QStringLiteral("repo"), QStringLiteral("bol-van/zapret2")},
            {QStringLiteral("installedTag"), QStringLiteral("v0.9.5")},
            {QStringLiteral("latestTag"), QStringLiteral("v0.9.5")},
            {QStringLiteral("updateAvailable"), false},
            {QStringLiteral("status"), QStringLiteral("up-to-date")},
        }},
        {QStringLiteral("flowseal"), QVariantMap{
            {QStringLiteral("installed"), false},
            {QStringLiteral("repo"), QStringLiteral("Flowseal/zapret-discord-youtube")},
            {QStringLiteral("installedTag"), QStringLiteral("")},
            {QStringLiteral("latestTag"), QStringLiteral("2.0.0")},
            {QStringLiteral("updateAvailable"), false},
            {QStringLiteral("status"), QStringLiteral("not-installed")},
        }},
    };
    m_zapretAutotuneMap = QVariantMap{
        {QStringLiteral("running"), false},
        {QStringLiteral("flavor"), QStringLiteral("zapret2")},
        {QStringLiteral("targets"), QStringList{QStringLiteral("youtube"), QStringLiteral("discord")}},
        {QStringLiteral("currentIndex"), 2},
        {QStringLiteral("total"), 2},
        {QStringLiteral("currentProfile"), QStringLiteral("")},
        {QStringLiteral("bestProfileId"), QStringLiteral("zapret2-youtube-discord-multisplit")},
        {QStringLiteral("results"), QVariantList{
            QVariantMap{{QStringLiteral("profileId"), QStringLiteral("zapret2-youtube-discord-multisplit")}, {QStringLiteral("name"), QStringLiteral("YouTube + Discord (Multisplit + Fake)")}, {QStringLiteral("flavor"), QStringLiteral("zapret2")}, {QStringLiteral("youtubeOk"), true}, {QStringLiteral("youtubeMs"), 138}, {QStringLiteral("discordOk"), true}, {QStringLiteral("discordMs"), 94}, {QStringLiteral("score"), 1768}, {QStringLiteral("passedChecks"), 8}, {QStringLiteral("totalChecks"), 8}, {QStringLiteral("successPercent"), 100}, {QStringLiteral("medianMs"), 116}, {QStringLiteral("p95Ms"), 175}},
            QVariantMap{{QStringLiteral("profileId"), QStringLiteral("zapret2-fakedsplit-tls")}, {QStringLiteral("name"), QStringLiteral("TLS Fakedsplit Balanced")}, {QStringLiteral("flavor"), QStringLiteral("zapret2")}, {QStringLiteral("youtubeOk"), true}, {QStringLiteral("youtubeMs"), 192}, {QStringLiteral("discordOk"), true}, {QStringLiteral("discordMs"), 118}, {QStringLiteral("score"), 1690}, {QStringLiteral("passedChecks"), 8}, {QStringLiteral("totalChecks"), 8}, {QStringLiteral("successPercent"), 100}, {QStringLiteral("medianMs"), 155}, {QStringLiteral("p95Ms"), 218}},
        }},
    };

    m_selectedProfileKey = QStringLiteral("core:profiles/local/browser-demo");
    rebuildSettingsCache();
    rebuildMapPins();
    rebuildAppsCache();
    rebuildConnectionsCache();
    rebuildSelectedAppCache();
    emit xrayChanged();
    emit geodataHintsChanged();
    emit zapretChanged();
    emit zapretUpdatesChanged();
    emit zapretAutotuneChanged();
    emit uiReportChanged();
    emit adminLockChanged();
    updateTrayIcon();
}
