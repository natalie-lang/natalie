#include "natalie.hpp"
#include "natalie/integer_methods.hpp"
#include "natalie/llvm_runtime.hpp"
#include "natalie/rust_runtime.hpp"

namespace Natalie {

// "UTC", "Z", and "-00:00" make a UTC time. Other zones, including "+00:00"
// and 0, make a time with a fixed offset.
static bool zone_means_utc(Value zone) {
    if (!zone.is_string())
        return false;
    auto &name = zone.as_string()->string();
    return name == "UTC" || name == "Z" || name == "-00:00";
}

TimeObject *TimeObject::at(Env *env, ClassObject *klass, Value time, Optional<Value> subsec, Optional<Value> unit) {
    if (time.is_a(env, GlobalEnv::the()->Time()))
        return KernelModule::dup(env, time).as_time();
    RationalObject *rational = convert_rational(env, time);
    if (subsec) {
        auto scale = convert_unit(env, unit.value_or("microsecond"_s));
        rational = rational->add(env, convert_rational(env, subsec.value())->div(env, scale)).as_rational();
    }
    return create(env, klass, rational, Mode::Localtime);
}

TimeObject *TimeObject::at(Env *env, ClassObject *klass, Value time, Optional<Value> subsec, Optional<Value> unit, Optional<Value> in) {
    if (time.is_a(env, GlobalEnv::the()->Time()) && subsec)
        env->raise("TypeError", "can't convert {} into an exact number", time->klass()->inspected(env));
    auto result = at(env, klass, time, subsec, unit);
    if (in) {
        static const auto utc_to_local = "utc_to_local"_s;
        result->set_fixed_offset(normalize_timezone(env, in.value(), utc_to_local, result->instant_as_utc(env)), zone_means_utc(in.value()));
        result->m_zone = strdup("UTC");
        result->m_time.tm_zone = result->m_zone;
    }
    return result;
}

TimeObject *TimeObject::local(Env *env, Value year, Optional<Value> month, Optional<Value> mday, Optional<Value> hour, Optional<Value> min, Optional<Value> sec, Optional<Value> usec) {
    TimeObject *result = TimeObject::create();
    result->build_time(env, year, month, mday, hour, min, sec);
    int seconds = mktime(&result->m_time);
    result->m_mode = Mode::Localtime;
    result->m_integer = seconds;
    if (usec && usec->is_integer()) {
        result->set_subsec(env, usec->integer());
    }
    return result;
}

TimeObject *TimeObject::create(Env *env) {
    std::lock_guard<std::recursive_mutex> lock(g_gc_recursive_mutex);
    return now(env, nullptr);
}

// Time.new
TimeObject *TimeObject::initialize(Env *env, Optional<Value> year, Optional<Value> month, Optional<Value> mday, Optional<Value> hour, Optional<Value> min, Optional<Value> sec, Optional<Value> tmzone, Optional<Value> in) {
    if (!year)
        return now(env, nullptr);

    if (year->is_nil()) {
        env->raise("TypeError", "Year cannot be nil");
    } else {
        auto result = now(env, nullptr);
        result->build_time(env, year.value(), month, mday, hour, min, sec);
        result->m_subsec = Optional<Value>();
        static const auto local_to_utc = "local_to_utc"_s;
        if (tmzone && in && !tmzone->is_nil() && !in->is_nil())
            env->raise("ArgumentError", "timezone argument given as positional and keyword arguments");
        auto zone = tmzone && !tmzone->is_nil() ? tmzone : in;
        if (zone && !zone->is_nil()) {
            auto offset = normalize_timezone(env, zone.value(), local_to_utc, result->wall_clock_as_utc(env));
            result->m_integer = Integer(timegm(&result->m_time)) - offset;
            result->set_fixed_offset(offset, zone_means_utc(zone.value()));
        } else {
            result->m_integer = mktime(&result->m_time);
            result->m_mode = Mode::Localtime;
        }

        return result;
    }
}

TimeObject *TimeObject::now(Env *env, ClassObject *klass, Optional<Value> in) {
    struct timespec ts;
    timespec_get(&ts, TIME_UTC);
    struct tm time = *::localtime(&ts.tv_sec);
    TimeObject *result;
    if (klass)
        result = TimeObject::create(klass);
    else
        result = TimeObject::create();
    result->m_time = time;
    result->m_mode = Mode::Localtime;
    result->m_integer = ts.tv_sec;
    result->set_subsec(env, ts.tv_nsec);
    if (in) {
        static const auto utc_to_local = "utc_to_local"_s;
        result->set_fixed_offset(normalize_timezone(env, in.value(), utc_to_local, result->instant_as_utc(env)), zone_means_utc(in.value()));
    }
    return result;
}

TimeObject *TimeObject::utc(Env *env, Value year, Optional<Value> month, Optional<Value> mday, Optional<Value> hour, Optional<Value> min, Optional<Value> sec, Optional<Value> subsec_arg) {
    TimeObject *result = TimeObject::create();
    result->build_time(env, year, month, mday, hour, min, sec);
    result->m_time.tm_gmtoff = 0;
    int seconds = timegm(&result->m_time);
    result->m_mode = Mode::UTC;
    result->m_integer = seconds;
    if (subsec_arg && !subsec_arg.value().is_nil()) {
        auto subsec = subsec_arg.value();
        if (subsec.is_integer()) {
            auto integer = subsec.integer();
            if (integer < 0 || integer >= 1000000)
                env->raise("ArgumentError", "subsecx out of range");
            result->m_subsec = RationalObject::create(env, integer, Integer(1000000));
        } else if (subsec.is_rational()) {
            result->m_subsec = subsec.as_rational()->div(env, Value::integer(1000000));
        } else {
            env->raise("TypeError", "can't convert {} into an exact number", subsec.klass()->inspect_module());
        }
    }
    return result;
}

Value TimeObject::add(Env *env, Value other) {
    if (other.is_time()) {
        env->raise("TypeError", "time + time?");
    } else if (other.is_nil() || other.is_string() || !other.respond_to(env, "to_r"_s)) {
        env->raise("TypeError", "can't convert {} into an exact number", other.klass()->inspect_module());
    }
    RationalObject *rational = to_r(env).as_rational();
    rational = rational->add(env, other.send(env, "to_r"_s).as_rational()).as_rational();
    auto result = TimeObject::create(env, GlobalEnv::the()->Time(), rational, m_mode);
    if (m_mode != Mode::Localtime)
        result->set_fixed_offset(m_time.tm_gmtoff, m_mode == Mode::UTC);
    return result;
}

Value TimeObject::asctime(Env *env) {
    return build_string(&m_time, "%a %b %e %T %Y");
}

Value TimeObject::cmp(Env *env, Value other) {
    if (other.is_time()) {
        auto time = other.as_time();
        if (m_integer > time->m_integer) {
            return Value::integer(1);
        } else if (m_integer < time->m_integer) {
            return Value::integer(-1);
        } else {
            return subsec(env).send(env, "to_r"_s).as_rational()->cmp(env, time->subsec(env).send(env, "to_r"_s));
        }
    } else {
        auto result = other.send(env, "<=>"_s, { this });
        if (result.is_nil()) {
            return result;
        } else {
            if (result.send(env, ">"_s, { Value::integer(0) }).is_true()) {
                return Value::integer(-1);
            } else if (result.send(env, "<"_s, { Value::integer(0) }).is_true()) {
                return Value::integer(1);
            } else {
                return Value::integer(0);
            }
        }
    }
}

bool TimeObject::eql(Env *env, Value other) {
    if (other.is_time()) {
        auto time = other.as_time();
        if (m_integer == time->m_integer) {
            if (m_subsec && time->m_subsec && m_subsec->as_rational()->eq(env, time->m_subsec.value())) {
                return true;
            } else if (!m_subsec && !time->m_subsec) {
                return true;
            }
        }
    }
    return false;
}

Value TimeObject::localtime(Env *env, Optional<Value> zone) {
    assert_not_frozen(env);
    if (zone && !zone->is_nil()) {
        static const auto utc_to_local = "utc_to_local"_s;
        set_fixed_offset(normalize_timezone(env, zone.value(), utc_to_local, instant_as_utc(env)), zone_means_utc(zone.value()));
        return this;
    }
    auto seconds = static_cast<time_t>(m_integer.to_nat_int_t());
    m_time = *::localtime(&seconds);
    m_mode = Mode::Localtime;
    return this;
}

Value TimeObject::gmtime(Env *env) {
    if (is_utc(env))
        return this;
    assert_not_frozen(env);
    auto next_obj = to_utc(env).as_time();
    m_integer = next_obj->m_integer;
    m_mode = next_obj->m_mode;
    m_subsec = next_obj->m_subsec;
    m_time = next_obj->m_time;
    free(m_zone);
    m_zone = strdup("UTC");
    return this;
}

Value TimeObject::hour(Env *) const {
    return Value::integer(m_time.tm_hour);
}

Value TimeObject::inspect(Env *env) {
    StringObject *result = build_string(&m_time, "%Y-%m-%d %H:%M:%S").as_string();
    if (m_subsec) {
        auto integer = m_subsec->as_rational()->mul(env, Value::integer(1000000000)).as_rational()->to_i(env);
        auto string = integer.to_s(env);
        auto length = string->length();
        if (length > 9) {
            string->truncate(9);
        } else if (length < 9) {
            TM::String string_with_prefix(9 - length, '0');
            string_with_prefix.append(string->string());
            string->set_str(std::move(string_with_prefix));
        }
        result->append_char('.');
        result->append(strip_zeroes(string));
    }
    if (m_time.tm_gmtoff) {
        auto offset = m_time.tm_gmtoff;
        auto sign = offset < 0 ? '-' : '+';
        if (offset < 0)
            offset = -offset;
        result->append(String::format(" {}{}{}", sign, offset / 36000, (offset / 3600) % 10));
        result->append(String::format("{}{}", (offset % 3600) / 600, (offset % 600) / 60));
    } else {
        result->append(" UTC");
    }
    return result;
}

Value TimeObject::mday(Env *) const {
    return Value::integer(m_time.tm_mday);
}

Value TimeObject::min(Env *) const {
    return Value::integer(m_time.tm_min);
}

Value TimeObject::minus(Env *env, Value other) {
    if (other.is_time()) {
        return to_r(env).as_rational()->sub(env, other.as_time()->to_r(env)).as_rational()->to_f(env);
    }
    if (other.is_nil() || other.is_string() || !other.respond_to(env, "to_r"_s)) {
        env->raise("TypeError", "can't convert {} into an exact number", other.klass()->inspect_module());
    }
    RationalObject *rational = to_r(env).as_rational()->sub(env, other.send(env, "to_r"_s)).as_rational();
    auto result = TimeObject::create(env, GlobalEnv::the()->Time(), rational, m_mode);
    if (m_mode != Mode::Localtime)
        result->set_fixed_offset(m_time.tm_gmtoff, m_mode == Mode::UTC);
    return result;
}

Value TimeObject::month(Env *) const {
    return Value::integer(m_time.tm_mon + 1);
}

Value TimeObject::nsec(Env *env) {
    if (m_subsec) {
        return m_subsec->as_rational()->mul(env, Value::integer(1000000000)).as_rational()->to_i(env);
    } else {
        return Value::integer(0);
    }
}

Value TimeObject::sec(Env *) const {
    return Value::integer(m_time.tm_sec);
}

Value TimeObject::strftime(Env *env, Value format) {
    return build_string(&m_time, format.as_string()->c_str(), format.as_string()->encoding()->num());
}

Value TimeObject::subsec(Env *) {
    if (m_subsec) {
        return m_subsec.value();
    } else {
        return Value::integer(0);
    }
}

Value TimeObject::to_a(Env *env) const {
    auto dstval = bool_object(isdst(env));
    return ArrayObject::create({ sec(env), min(env), hour(env), mday(env), month(env), year(env), wday(env), yday(env), dstval, zone(env) });
}

Value TimeObject::to_f(Env *env) {
    Value result = IntegerMethods::to_f(m_integer);
    if (m_subsec) {
        result = result.as_float()->add(env, m_subsec->as_rational());
    }
    return result;
}

Value TimeObject::to_r(Env *env) {
    Value result = RationalObject::create(env, m_integer, Integer(1));
    if (m_subsec) {
        result = result.as_rational()->add(env, m_subsec->as_rational());
    }
    return result;
}

Value TimeObject::to_s(Env *env) {
    if (m_time.tm_gmtoff) {
        return build_string(&m_time, "%Y-%m-%d %H:%M:%S %z");
    } else {
        return build_string(&m_time, "%Y-%m-%d %H:%M:%S UTC");
    }
}

Value TimeObject::to_utc(Env *env) {
    return utc(env, year(env), month(env), mday(env), hour(env), min(env), sec(env), subsec(env))->minus(env, utc_offset(env));
}

Value TimeObject::usec(Env *env) {
    if (m_subsec) {
        return m_subsec->as_rational()->mul(env, Value::integer(1000000)).as_rational()->to_i(env);
    } else {
        return Value::integer(0);
    }
}

Value TimeObject::utc_offset(Env *env) const {
    return Value::integer((nat_int_t)m_time.tm_gmtoff);
}

Value TimeObject::wday(Env *) const {
    return Value::integer(m_time.tm_wday);
}

Value TimeObject::yday(Env *) const {
    return Value::integer(m_time.tm_yday + 1);
}

Value TimeObject::year(Env *) const {
    return Value::integer(m_time.tm_year + 1900);
}

// utc-offset and military timezone decoding
// Keep these tags in sync with src/time_object.rs.
enum class TimeField : uint8_t {
    Plain,
    Bounded,
    Month,
    Timezone,
};

enum class ZoneConversion : uint8_t {
    None,
    UtcToLocal,
    LocalToUtc,
};

extern "C" Rust::Status nat_rust_normalize_time_field(Env *, TimeField, uint64_t, int64_t, int64_t, ZoneConversion, uint64_t, int64_t *, std::exception_ptr *, uint64_t *) noexcept;

extern "C" Rust::Status nat_rust_time_exact_number_error(Env *env, uint64_t value, std::exception_ptr *native_exception, uint64_t *payload) noexcept {
    return Rust::capture_status([&]() -> Rust::Status {
        env->raise("TypeError", "can't convert {} into an exact number", nat_llvm_unpack(value).klass()->inspected(env));
    },
        native_exception, payload);
}

static nat_int_t normalize_time_field(Env *env, TimeField field, Value value, nat_int_t minimum = 0, nat_int_t maximum = 0, ZoneConversion conversion = ZoneConversion::None, Value time = Value::nil()) {
    int64_t result = 0;
    std::exception_ptr native_exception;
    uint64_t payload = 0;
    auto status = nat_rust_normalize_time_field(env, field, nat_llvm_pack(value), minimum, maximum, conversion, nat_llvm_pack(time), &result, &native_exception, &payload);
    Rust::unwrap(status, payload, native_exception);
    return result;
}

nat_int_t TimeObject::normalize_timezone(Env *env, Value val, NonNullPtr<SymbolObject> tzobj, Value time) {
    auto conversion = tzobj.ptr() == "local_to_utc"_s ? ZoneConversion::LocalToUtc : ZoneConversion::UtcToLocal;
    return normalize_time_field(env, TimeField::Timezone, val, 0, 0, conversion, time);
}

// Keep the instant and show its wall clock at a fixed offset from UTC.
void TimeObject::set_fixed_offset(nat_int_t offset, bool utc) {
    auto shifted = static_cast<time_t>(m_integer.to_nat_int_t() + offset);
    m_time = *::gmtime(&shifted);
    m_time.tm_gmtoff = offset;
    m_mode = utc ? Mode::UTC : Mode::FixedOffset;
}

Value TimeObject::instant_as_utc(Env *env) const {
    return create(env, nullptr, RationalObject::create(env, m_integer, Integer(1)), Mode::UTC);
}

// The wall clock fields of this time, read as UTC.
Value TimeObject::wall_clock_as_utc(Env *env) const {
    auto fields = m_time;
    auto seconds = timegm(&fields);
    return create(env, nullptr, RationalObject::create(env, Integer(seconds), Integer(1)), Mode::UTC);
}

nat_int_t TimeObject::normalize_field(Env *env, Value val) {
    return normalize_time_field(env, TimeField::Plain, val);
}

nat_int_t TimeObject::normalize_field(Env *env, Value val, nat_int_t minval, nat_int_t maxval) {
    return normalize_time_field(env, TimeField::Bounded, val, minval, maxval);
}

nat_int_t TimeObject::normalize_month(Env *env, Value val) {
    return normalize_time_field(env, TimeField::Month, val);
}

RationalObject *TimeObject::convert_rational(Env *env, Value value) {
    if (value.is_integer()) {
        return RationalObject::create(env, value.integer(), Integer(1));
    } else if (value.is_rational()) {
        return value.as_rational();
    } else if (value.respond_to(env, "to_r"_s) && value.respond_to(env, "to_int"_s)) {
        return value.send(env, "to_r"_s).as_rational();
    } else if (value.respond_to(env, "to_int"_s)) {
        return RationalObject::create(env, value.to_int(env), Integer(1));
    } else {
        env->raise("TypeError", "can't convert {} into an exact number", value.klass()->inspect_module());
    }
}

Value TimeObject::convert_unit(Env *env, Value value) {
    if (value == "millisecond"_s) {
        return Value::integer(1000);
    } else if (value == "microsecond"_s || value == "usec"_s) {
        return Value::integer(1000000);
    } else if (value == "nanosecond"_s || value == "nsec"_s) {
        return Value::integer(1000000000);
    } else {
        env->raise("ArgumentError", "unexpected unit: {}", value.inspected(env));
    }
}

TimeObject *TimeObject::create(Env *env, ClassObject *klass, RationalObject *rational, Mode mode) {
    Integer integer;
    RationalObject *subseconds;
    TimeObject *result;
    if (klass)
        result = TimeObject::create(klass);
    else
        result = TimeObject::create();
    if (rational->send(env, "<"_s, { Value::integer(0) }).is_true()) {
        auto floor = rational->floor(env);
        integer = floor.send(env, "to_i"_s).integer();
        subseconds = rational->sub(env, floor).as_rational();
    } else {
        integer = rational->to_i(env).integer();
        subseconds = rational->sub(env, integer).as_rational();
    }
    time_t seconds = (time_t)integer.to_nat_int_t();
    if (mode == Mode::UTC) {
        result->m_time = *::gmtime(&seconds);
    } else {
        result->m_time = *::localtime(&seconds);
    }
    result->m_mode = mode;
    result->m_integer = integer;
    result->set_subsec(env, subseconds);
    return result;
}

void TimeObject::build_time(Env *env, Value year, Optional<Value> month, Optional<Value> mday, Optional<Value> hour, Optional<Value> min, Optional<Value> sec_arg) {
    m_time = { 0 };
    m_time.tm_year = TimeObject::normalize_field(env, year) - 1900;
    m_time.tm_mon = 0;
    m_time.tm_mday = 1;
    m_time.tm_hour = 0;
    m_time.tm_min = 0;
    m_time.tm_sec = 0;
    m_time.tm_isdst = -1; // dst-unknown == -1 ; mktime() will set to 0 or 1.

    if (month) {
        m_time.tm_mon = TimeObject::normalize_month(env, month.value());
    }
    if (mday) {
        m_time.tm_mday = TimeObject::normalize_field(env, mday.value(), 1, 31);
    }
    if (hour) {
        m_time.tm_hour = TimeObject::normalize_field(env, hour.value(), 0, 24);
    }
    if (min) {
        m_time.tm_min = TimeObject::normalize_field(env, min.value(), 0, 59);
    }
    if (sec_arg && !sec_arg->is_nil()) {
        auto sec = sec_arg.value();
        if (sec.is_string()) {
            // ensure base10 conversion for case of "01" input
            sec = KernelModule::Integer(env, sec, 10, true);
        }
        if (sec.is_integer()) {
            auto sec_i = sec.integer().to_nat_int_t();
            if (sec_i < 0 || sec_i > 59) {
                env->raise("ArgumentError", "argument out of range");
            }
            m_time.tm_sec = sec_i;
        } else {
            RationalObject *rational = convert_rational(env, sec);
            auto divmod = rational->send(env, "divmod"_s, { Value::integer(1) }).as_array();
            m_time.tm_sec = divmod->first().integer().to_nat_int_t();
            set_subsec(env, divmod->last().as_rational());
        }
    }
}

void TimeObject::set_subsec(Env *env, long nsec) {
    if (nsec > 0) {
        m_subsec = RationalObject::create(env, Integer(nsec), Integer(1000000000));
    }
}

void TimeObject::set_subsec(Env *env, Integer usec) {
    if (usec < 0 || usec >= 1000000)
        env->raise("ArgumentError", "subsecx out of range");

    if (!usec.is_zero())
        m_subsec = RationalObject::create(env, usec, Integer(1000000));
}

void TimeObject::set_subsec(Env *, RationalObject *subsec) {
    if (!subsec->is_zero())
        m_subsec = subsec;
}

Value TimeObject::build_string(const tm *time, const char *format, Encoding encoding) {
    // Darwin's strftime uses the process timezone for %z rather than tm_gmtoff.
    String normalized_format;
    for (size_t i = 0; format[i]; ++i) {
        if (format[i] == '%' && format[i + 1]) {
            if (format[i + 1] == 'z') {
                auto offset = time->tm_gmtoff;
                char zone[32];
                snprintf(zone, sizeof(zone), "%c%02ld%02ld", offset < 0 ? '-' : '+', std::abs(offset / 3600), std::abs(offset / 60 % 60));
                normalized_format.append(zone);
                ++i;
                continue;
            }
            normalized_format.append_char(format[i++]);
        }
        normalized_format.append_char(format[i]);
    }
    int maxsize = 32;
    auto buffer = new char[maxsize];
    auto length = ::strftime(buffer, maxsize, normalized_format.c_str(), time);
    String str { std::move(buffer), length };
    return StringObject::create(std::move(str), encoding);
}

Value TimeObject::strip_zeroes(StringObject *string) {
    nat_int_t last_char;
    nat_int_t len = static_cast<nat_int_t>(string->length());
    const char *c_str = string->c_str();
    for (last_char = len - 1; last_char >= 0; last_char--) {
        char c = c_str[last_char];
        if (c != '0')
            break;
    }
    if (last_char < 0) {
        return StringObject::create();
    } else {
        size_t new_length = static_cast<size_t>(last_char + 1);
        return StringObject::create(c_str, new_length);
    }
}

// NATFIXME: unclear conditions to return nil, logic may be off here.
Value TimeObject::zone(Env *env) const {
    if (is_utc(env))
        return StringObject::create("UTC", Encoding::US_ASCII);
    if (m_mode == Mode::FixedOffset || m_time.tm_gmtoff != 0 || !m_zone)
        return Value::nil();
    return StringObject::create(m_zone, Encoding::US_ASCII);
}

}
