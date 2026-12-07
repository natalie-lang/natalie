if $c_extension_fixture_fail_initialization
  $c_extension_fixture_fail_initialization = false
  raise 'extension setup failed'
end

class CExtensionFixture
end
