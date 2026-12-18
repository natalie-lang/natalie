require 'bundler/setup'
require 'sinatra/base'
require 'rackup/handler/webrick'

class App < Sinatra::Base
  get '/' do
    content_type 'text/plain'
    "Hello, world.\n"
  end
end

Rackup::Handler::WEBrick.run(App, Host: '0.0.0.0', Port: 9292)
