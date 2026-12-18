require 'bundler/setup'
require 'natalie/erb_macro'
require 'sinatra/base'
require 'rackup/handler/webrick'

class App < Sinatra::Base
  get '/' do
    name = params.fetch('name', 'world')
    erb_file! 'views/index.erb'
  end
end

Rackup::Handler::WEBrick.run(App, Host: '0.0.0.0', Port: 9292)
