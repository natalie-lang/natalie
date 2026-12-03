describe :language___FILE__, shared: true do
  before :each do
    CodeLoadingSpecs.spec_setup
    @path = File.join(CODE_LOADING_DIR, "file_fixture.rb")
  end

  after :each do
    CodeLoadingSpecs.spec_cleanup
  end

  it "equals the absolute path of a file loaded by an absolute path" do
    NATFIXME 'equals the absolute path of a file loaded by an absolute path', exception: NoMethodError, condition: ['The __FILE__ pseudo-variable with require equals the absolute path of a file loaded by an absolute path', 'The __FILE__ pseudo-variable with load equals the absolute path of a file loaded by an absolute path'].include?(MSpec.current.state.description) do
      @object.send(@method, @path).should == true
      ScratchPad.recorded.should == [@path]
    end
  end

  it "equals the absolute path of a file loaded by a relative path" do
    NATFIXME 'equals the absolute path of a file loaded by a relative path', exception: LoadError, condition: ['The __FILE__ pseudo-variable with require equals the absolute path of a file loaded by a relative path', 'The __FILE__ pseudo-variable with load equals the absolute path of a file loaded by a relative path'].include?(MSpec.current.state.description) do
      $LOAD_PATH << "."
      Dir.chdir CODE_LOADING_DIR do
        @object.send(@method, "file_fixture.rb").should == true
      end
      ScratchPad.recorded.should == [@path]
    end
  end
end
