class Time
  include Comparable

  class << self
    alias gm utc
    alias mktime local

    private

    def _load(data)
      raise TypeError, 'marshaled time format differ' unless data.bytesize == 8
      date, clock = data.unpack('V2')
      return at(date, clock) if date < 0x80000000

      year = ((date >> 14) & 0xffff) + 1900
      month = ((date >> 10) & 15) + 1
      day = (date >> 5) & 31
      time = utc(year, month, day, date & 31, clock >> 26, (clock >> 20) & 63, clock & 0xfffff)
      (date & 0x40000000).zero? ? time.localtime : time
    end
  end

  alias ctime asctime
  alias day mday
  alias gmt? utc?
  alias mon month
  alias tv_nsec nsec
  alias tv_sec to_i
  alias tv_usec usec

  def sunday?
    wday == 0
  end

  def monday?
    wday == 1
  end

  def tuesday?
    wday == 2
  end

  def wednesday?
    wday == 3
  end

  def thursday?
    wday == 4
  end

  def friday?
    wday == 5
  end

  def saturday?
    wday == 6
  end

  private def _dump(depth = -1)
    time = getutc
    year = time.year - 1900
    raise ArgumentError, 'year out of range for marshal' unless year.between?(0, 0xffff)
    flags = utc? ? 0xc0000000 : 0x80000000
    date = flags | (year << 14) | ((time.month - 1) << 10) | (time.day << 5) | time.hour
    clock = (time.min << 26) | (time.sec << 20) | time.usec
    [date, clock].pack('V2')
  end

  def deconstruct_keys(keys)
    output = { year:, month:, day:, yday:, wday:, hour:, min:, sec:, subsec:, dst: dst?, zone: }
    return output if keys.nil?
    raise TypeError, "wrong argument type #{keys.class} (expected Array or nil)" unless keys.is_a?(Array)
    output.slice(*keys)
  end
end
