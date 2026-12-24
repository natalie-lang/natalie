require 'json'
require 'net/http'

def nightly_stats(results)
  details = {}
  results.sort.each do |path, result|
    *directories, file = path.split('/')
    parent = directories.reduce(details) { |node, part| node[part] ||= {} }
    parent[file] = result
  end

  files = results.values
  {
    'Successful Examples' => files.sum { |file| file.fetch('success') },
    'Failed Examples' => files.sum { |file| file.fetch('failures') },
    'Errored Examples' => files.sum { |file| file.fetch('errors') },
    'Compile Errors' => files.count { |file| !file.fetch('compiled') },
    'Crashes' => files.count { |file| file.fetch('crashed') },
    'Timeouts' => files.count { |file| file.fetch('timeouted') },
    'Details' => details
  }
end

def merge_shards(paths)
  results = {}
  manifest = nil
  paths.each do |path|
    shard = JSON.parse(File.read(path))
    manifest ||= shard.fetch('specs')
    raise "Inconsistent spec list in #{path}" unless manifest == shard.fetch('specs')
    results.merge!(shard.fetch('results')) { |spec| raise "Duplicate spec: #{spec}" }
  end
  raise 'Incomplete nightly results' if results.empty? || results.keys.sort != manifest

  results
end

return unless __FILE__ == $PROGRAM_NAME

stats = nightly_stats(merge_shards(ARGV))
p stats.except('Details')

def send_stats(stats)
  uri = URI('https://natalie-lang.org/stats')
  https = Net::HTTP.new(uri.host, uri.port)
  https.use_ssl = true
  request = Net::HTTP::Post.new(uri)
  form = { 'secret' => ENV.fetch('STATS_API_SECRET') }
  form['stats'] = stats.to_json if stats
  request.set_form(form, 'multipart/form-data')
  https.request(request)
end

puts 'Testing stats server before upload...'
response = send_stats(nil)
if response.code == '400' && response.body == 'missing "stats" param'
  puts 'Server responded as expected.'
else
  puts 'Server did not respond as expected. I expected to see a 400 error about missing stats.'
  p(status: response.code, body: response.body)
  exit 1
end

response = send_stats(stats)
if response.code == '201' && response.body.strip == 'ok'
  puts 'Stats accepted by server.'
else
  puts 'Server did not respond as expected. I expected to see a 201 and an "ok" body.'
  p(status: response.code, body: response.body)
  exit 1
end
